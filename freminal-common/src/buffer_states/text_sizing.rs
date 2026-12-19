// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Typed values of the kitty text sizing protocol (`OSC 66 ; metadata ; text`).
//!
//! Every type here can hold only a value the protocol allows, so a consumer
//! never re-checks a range. The constructors that take a number come in two
//! forms: `new` refuses a value outside the range, and `clamped` pulls it
//! into the range, which is how the parser treats a number that parses but is
//! too large.

use std::fmt;

/// Maximum size of the text of one text sizing sequence, in bytes.
///
/// The protocol limits the text to 4096 bytes of escape-safe UTF-8.
pub const MAX_TEXT_SIZING_TEXT_BYTES: usize = 4096;

/// The integer scale of a text sizing block (`s=`), 1 to 7.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextScale(u8);

impl TextScale {
    /// The smallest scale: ordinary size.
    pub const MIN: u8 = 1;
    /// The largest scale.
    pub const MAX: u8 = 7;

    /// `value` as a scale, or `None` outside 1 to 7.
    #[must_use]
    pub const fn new(value: u8) -> Option<Self> {
        if value >= Self::MIN && value <= Self::MAX {
            Some(Self(value))
        } else {
            None
        }
    }

    /// `value` pulled into 1 to 7 (zero becomes 1).
    #[must_use]
    pub fn clamped(value: u32) -> Self {
        let in_range = value.clamp(u32::from(Self::MIN), u32::from(Self::MAX));
        Self(u8::try_from(in_range).unwrap_or(Self::MAX))
    }

    /// The scale, 1 to 7.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl Default for TextScale {
    fn default() -> Self {
        Self(Self::MIN)
    }
}

/// The explicit width of a text sizing block (`w=`), in cells before scaling:
/// 0 to 7, where 0 means the text's natural width.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ExplicitWidth(u8);

impl ExplicitWidth {
    /// The largest explicit width.
    pub const MAX: u8 = 7;

    /// The natural width: the text is split into cells as ordinary text is.
    pub const NATURAL: Self = Self(0);

    /// `value` as a width, or `None` above 7.
    #[must_use]
    pub const fn new(value: u8) -> Option<Self> {
        if value <= Self::MAX {
            Some(Self(value))
        } else {
            None
        }
    }

    /// `value` pulled down to at most 7.
    #[must_use]
    pub fn clamped(value: u32) -> Self {
        let in_range = value.min(u32::from(Self::MAX));
        Self(u8::try_from(in_range).unwrap_or(Self::MAX))
    }

    /// The width in cells, 0 to 7.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }

    /// Whether the width is the natural one (`w=0`).
    #[must_use]
    pub const fn is_natural(self) -> bool {
        self.0 == 0
    }
}

impl Default for ExplicitWidth {
    fn default() -> Self {
        Self::NATURAL
    }
}

/// A fractional scale `n/d` (`n=` and `d=`), always a proper fraction: `n` is
/// at least 1 and less than `d`, and `d` is at most 15.
///
/// Held as `Option<FractionalScale>`; `None` is "no fraction".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FractionalScale {
    numerator: u8,
    denominator: u8,
}

impl FractionalScale {
    /// The largest numerator or denominator the protocol carries.
    pub const MAX: u8 = 15;

    /// `numerator / denominator`, or `None` unless
    /// `1 <= numerator < denominator <= 15`.
    #[must_use]
    pub const fn new(numerator: u8, denominator: u8) -> Option<Self> {
        if numerator >= 1 && numerator < denominator && denominator <= Self::MAX {
            Some(Self {
                numerator,
                denominator,
            })
        } else {
            None
        }
    }

    /// The fraction of two numbers that parsed but may be out of range: each
    /// is first pulled down to 15, and the result is `None` when they do not
    /// then make a proper fraction (`d <= n`, or either is zero).
    #[must_use]
    pub fn from_clamped(numerator: u32, denominator: u32) -> Option<Self> {
        let max = u32::from(Self::MAX);
        let numerator = u8::try_from(numerator.min(max)).ok()?;
        let denominator = u8::try_from(denominator.min(max)).ok()?;
        Self::new(numerator, denominator)
    }

    /// The numerator, 1 to 14.
    #[must_use]
    pub const fn numerator(self) -> u8 {
        self.numerator
    }

    /// The denominator, 2 to 15.
    #[must_use]
    pub const fn denominator(self) -> u8 {
        self.denominator
    }
}

/// Where a fractionally scaled area sits vertically inside its block (`v=`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VerticalAlign {
    /// `v=0`: the top of the block.
    #[default]
    Top,
    /// `v=1`: the bottom of the block.
    Bottom,
    /// `v=2`: the middle of the block.
    Centre,
}

impl VerticalAlign {
    /// The alignment a `v=` value names, with anything above 2 read as 2.
    #[must_use]
    pub const fn from_clamped(value: u32) -> Self {
        match value {
            0 => Self::Top,
            1 => Self::Bottom,
            _ => Self::Centre,
        }
    }
}

/// Where a fractionally scaled area sits horizontally inside its block (`h=`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HorizontalAlign {
    /// `h=0`: the left of the block.
    #[default]
    Left,
    /// `h=1`: the right of the block.
    Right,
    /// `h=2`: the middle of the block.
    Centre,
}

impl HorizontalAlign {
    /// The alignment an `h=` value names, with anything above 2 read as 2.
    #[must_use]
    pub const fn from_clamped(value: u32) -> Self {
        match value {
            0 => Self::Left,
            1 => Self::Right,
            _ => Self::Centre,
        }
    }
}

/// The metadata of one text sizing sequence, validated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TextSizing {
    /// The integer scale (`s=`).
    pub scale: TextScale,
    /// The explicit width (`w=`).
    pub width: ExplicitWidth,
    /// The fractional scale (`n=` and `d=`), if they made a proper fraction.
    pub fractional: Option<FractionalScale>,
    /// The vertical alignment (`v=`).
    pub vertical: VerticalAlign,
    /// The horizontal alignment (`h=`).
    pub horizontal: HorizontalAlign,
}

/// Why a text is not acceptable as the text of a text sizing sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextSizingTextError {
    /// The text is empty.
    Empty,
    /// The text is longer than [`MAX_TEXT_SIZING_TEXT_BYTES`].
    TooLong,
    /// The text is not valid UTF-8.
    NotUtf8,
    /// The text holds a C0 control, DEL or a C1 control.
    ControlCharacter,
}

/// The text of a text sizing sequence: non-empty, at most
/// [`MAX_TEXT_SIZING_TEXT_BYTES`] bytes of UTF-8, with no C0, DEL or C1
/// control character.
///
/// The text is content from the stream, so its `Debug` output names only its
/// length and it cannot reach a log through a `{:?}` of a value that holds it.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TextSizingText(String);

impl TextSizingText {
    /// Check `bytes` and keep them as text.
    ///
    /// # Errors
    /// Returns the first reason `bytes` is not acceptable: empty, over the
    /// cap, not UTF-8, or holding a control character.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, TextSizingTextError> {
        if bytes.is_empty() {
            return Err(TextSizingTextError::Empty);
        }
        if bytes.len() > MAX_TEXT_SIZING_TEXT_BYTES {
            return Err(TextSizingTextError::TooLong);
        }
        let text = std::str::from_utf8(bytes).map_err(|_| TextSizingTextError::NotUtf8)?;
        // `char::is_control` is exactly U+0000..=U+001F, U+007F and
        // U+0080..=U+009F.
        if text.chars().any(char::is_control) {
            return Err(TextSizingTextError::ControlCharacter);
        }
        Ok(Self(text.to_owned()))
    }

    /// The text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The length of the text in bytes.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.0.len()
    }

    /// Always false: the text is never empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for TextSizingText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TextSizingText({} bytes)", self.0.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_bounds() {
        assert_eq!(TextScale::new(0), None);
        assert_eq!(TextScale::new(1).map(TextScale::get), Some(1));
        assert_eq!(TextScale::new(7).map(TextScale::get), Some(7));
        assert_eq!(TextScale::new(8), None);
        assert_eq!(TextScale::default().get(), 1);
    }

    #[test]
    fn scale_clamps_into_range() {
        assert_eq!(TextScale::clamped(0).get(), 1);
        assert_eq!(TextScale::clamped(1).get(), 1);
        assert_eq!(TextScale::clamped(7).get(), 7);
        assert_eq!(TextScale::clamped(8).get(), 7);
        assert_eq!(TextScale::clamped(u32::MAX).get(), 7);
    }

    #[test]
    fn width_bounds() {
        assert_eq!(ExplicitWidth::new(0), Some(ExplicitWidth::NATURAL));
        assert_eq!(ExplicitWidth::new(7).map(ExplicitWidth::get), Some(7));
        assert_eq!(ExplicitWidth::new(8), None);
        assert!(ExplicitWidth::default().is_natural());
        assert!(!ExplicitWidth::clamped(1).is_natural());
    }

    #[test]
    fn width_clamps_down() {
        assert_eq!(ExplicitWidth::clamped(0).get(), 0);
        assert_eq!(ExplicitWidth::clamped(7).get(), 7);
        assert_eq!(ExplicitWidth::clamped(8).get(), 7);
        assert_eq!(ExplicitWidth::clamped(u32::MAX).get(), 7);
    }

    #[test]
    fn fraction_accepts_only_proper_fractions() {
        assert!(FractionalScale::new(1, 2).is_some());
        assert!(FractionalScale::new(14, 15).is_some());
        assert_eq!(FractionalScale::new(0, 0), None);
        assert_eq!(FractionalScale::new(0, 5), None);
        assert_eq!(FractionalScale::new(5, 0), None);
        assert_eq!(FractionalScale::new(5, 5), None);
        assert_eq!(FractionalScale::new(6, 5), None);
        assert_eq!(FractionalScale::new(1, 16), None);
    }

    #[test]
    fn fraction_clamps_before_checking() {
        let fraction = FractionalScale::from_clamped(1, 3);
        assert_eq!(fraction.map(FractionalScale::numerator), Some(1));
        assert_eq!(fraction.map(FractionalScale::denominator), Some(3));
        // 14 / 20 clamps to 14 / 15, still proper.
        assert_eq!(
            FractionalScale::from_clamped(14, 20),
            FractionalScale::new(14, 15)
        );
        // 20 / 30 clamps to 15 / 15, which is not.
        assert_eq!(FractionalScale::from_clamped(20, 30), None);
        assert_eq!(FractionalScale::from_clamped(u32::MAX, u32::MAX), None);
        assert_eq!(FractionalScale::from_clamped(0, 0), None);
    }

    #[test]
    fn alignment_values() {
        assert_eq!(VerticalAlign::from_clamped(0), VerticalAlign::Top);
        assert_eq!(VerticalAlign::from_clamped(1), VerticalAlign::Bottom);
        assert_eq!(VerticalAlign::from_clamped(2), VerticalAlign::Centre);
        assert_eq!(VerticalAlign::from_clamped(3), VerticalAlign::Centre);
        assert_eq!(HorizontalAlign::from_clamped(0), HorizontalAlign::Left);
        assert_eq!(HorizontalAlign::from_clamped(1), HorizontalAlign::Right);
        assert_eq!(HorizontalAlign::from_clamped(2), HorizontalAlign::Centre);
        assert_eq!(
            HorizontalAlign::from_clamped(u32::MAX),
            HorizontalAlign::Centre
        );
    }

    #[test]
    fn default_sizing_is_ordinary_text() {
        let sizing = TextSizing::default();
        assert_eq!(sizing.scale.get(), 1);
        assert!(sizing.width.is_natural());
        assert_eq!(sizing.fractional, None);
        assert_eq!(sizing.vertical, VerticalAlign::Top);
        assert_eq!(sizing.horizontal, HorizontalAlign::Left);
    }

    #[test]
    fn text_accepts_plain_and_multibyte_text() {
        let text = TextSizingText::from_bytes("a;b é 🙂".as_bytes());
        assert_eq!(text.as_ref().map(TextSizingText::as_str), Ok("a;b é 🙂"));
    }

    #[test]
    fn text_refuses_empty() {
        assert_eq!(
            TextSizingText::from_bytes(b""),
            Err(TextSizingTextError::Empty)
        );
    }

    #[test]
    fn text_refuses_c0_del_and_c1() {
        for bad in [
            "a\u{0}b", "a\nb", "a\tb", "a\u{1b}b", "a\u{7f}b", "a\u{80}b", "a\u{9f}b",
        ] {
            assert_eq!(
                TextSizingText::from_bytes(bad.as_bytes()),
                Err(TextSizingTextError::ControlCharacter),
                "{bad:?}"
            );
        }
        // U+00A0 is the first character after the C1 block and is allowed.
        assert!(TextSizingText::from_bytes("a\u{a0}b".as_bytes()).is_ok());
    }

    #[test]
    fn text_refuses_ill_formed_utf8() {
        for bad in [&b"\xff"[..], b"a\xc3", b"\xe9"] {
            assert_eq!(
                TextSizingText::from_bytes(bad),
                Err(TextSizingTextError::NotUtf8),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn text_cap_at_and_one_past() {
        let at_cap = vec![b'a'; MAX_TEXT_SIZING_TEXT_BYTES];
        assert_eq!(
            TextSizingText::from_bytes(&at_cap).map(|text| text.len()),
            Ok(MAX_TEXT_SIZING_TEXT_BYTES)
        );
        let past_cap = vec![b'a'; MAX_TEXT_SIZING_TEXT_BYTES + 1];
        assert_eq!(
            TextSizingText::from_bytes(&past_cap),
            Err(TextSizingTextError::TooLong)
        );
    }

    #[test]
    fn text_debug_names_only_the_length() {
        let text = TextSizingText::from_bytes(b"SECRETPAYLOAD");
        let shown = format!("{text:?}");
        assert!(!shown.contains("SECRET"), "{shown}");
        assert!(shown.contains("13 bytes"), "{shown}");
        let sizing_and_text = format!("{:?}", (TextSizing::default(), text));
        assert!(!sizing_and_text.contains("SECRET"), "{sizing_and_text}");
    }
}
