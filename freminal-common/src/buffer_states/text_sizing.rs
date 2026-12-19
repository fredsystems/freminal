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

/// The scale byte of a [`MulticellGeometry`]: exactly the values 1 to 7.
///
/// A fieldless `repr(u8)` enum rather than a `u8`, so that every other byte
/// value is a niche. That niche is what lets an enum holding a geometry (the
/// cell role) stay as small as the geometry itself.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum GeometryScale {
    S1 = 1,
    S2,
    S3,
    S4,
    S5,
    S6,
    S7,
}

impl GeometryScale {
    const fn from_scale(scale: TextScale) -> Self {
        // `TextScale` holds only 1 to 7, so the last arm is exactly 7.
        match scale.get() {
            1 => Self::S1,
            2 => Self::S2,
            3 => Self::S3,
            4 => Self::S4,
            5 => Self::S5,
            6 => Self::S6,
            _ => Self::S7,
        }
    }

    const fn get(self) -> u8 {
        self as u8
    }
}

/// Bit positions and widths of the 24 packed bits of a [`MulticellGeometry`].
mod geometry_bits {
    pub(super) const WIDTH_SHIFT: u32 = 0;
    pub(super) const WIDTH_MASK: u32 = 0b111;
    pub(super) const NUMERATOR_SHIFT: u32 = 3;
    pub(super) const DENOMINATOR_SHIFT: u32 = 7;
    pub(super) const FRACTION_MASK: u32 = 0b1111;
    pub(super) const VERTICAL_SHIFT: u32 = 11;
    pub(super) const HORIZONTAL_SHIFT: u32 = 13;
    pub(super) const ALIGN_MASK: u32 = 0b11;
    pub(super) const DX_SHIFT: u32 = 15;
    pub(super) const DX_MASK: u32 = 0b11_1111;
    pub(super) const DY_SHIFT: u32 = 21;
    pub(super) const DY_MASK: u32 = 0b111;
}

/// What one cell of a text sizing block knows about the block it belongs to:
/// the block's size and sizing, and where in the block the cell sits.
///
/// Every cell a block covers carries the same block fields and its own
/// offset, so a cell can be read, kept in scrollback and copied without a
/// look at its neighbours. The value is four bytes: a scale byte, then 24
/// packed bits (the block's width, the fractional scale, both alignments, and
/// the cell's column and row offset).
///
/// Only a valid combination can be built: a width of 1 to 7 scaled cells, an
/// offset inside the block, and a fraction that is proper or absent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MulticellGeometry {
    scale: GeometryScale,
    packed: [u8; 3],
}

impl MulticellGeometry {
    /// The geometry of the only cell of an unscaled one-column block: scale 1,
    /// width 1, no fraction, top and left alignment, offset 0 and 0.
    ///
    /// A stand-in for a geometry that is kept elsewhere, such as the class of a
    /// run-length-encoded cell; no block is made of it by this constant.
    pub const UNIT_BLOCK: Self = Self {
        scale: GeometryScale::S1,
        // Width 1 in the lowest three bits, every other field zero.
        packed: [1, 0, 0],
    };

    /// The geometry of the cell at column offset `dx` and row offset `dy` of a
    /// block `scale` times `width` cells wide (and `scale` rows tall), or
    /// `None` when `width` is not 1 to 7 or the offset is outside the block.
    ///
    /// `width` is the block's width before scaling and after resolving the
    /// natural width: an explicit `w` for a block with one, otherwise the
    /// natural width of its text (1 or 2). Whether the width was explicit is
    /// the cell's width source, not part of the geometry.
    #[must_use]
    pub fn new(
        scale: TextScale,
        width: u8,
        fractional: Option<FractionalScale>,
        vertical: VerticalAlign,
        horizontal: HorizontalAlign,
        dx: u8,
        dy: u8,
    ) -> Option<Self> {
        use geometry_bits::{
            DENOMINATOR_SHIFT, DX_SHIFT, DY_SHIFT, HORIZONTAL_SHIFT, NUMERATOR_SHIFT,
            VERTICAL_SHIFT, WIDTH_SHIFT,
        };

        if width == 0 || width > ExplicitWidth::MAX {
            return None;
        }
        let columns = u32::from(scale.get()) * u32::from(width);
        if u32::from(dx) >= columns || dy >= scale.get() {
            return None;
        }
        let (numerator, denominator) =
            fractional.map_or((0, 0), |f| (f.numerator(), f.denominator()));
        let vertical_bits = match vertical {
            VerticalAlign::Top => 0,
            VerticalAlign::Bottom => 1,
            VerticalAlign::Centre => 2,
        };
        let horizontal_bits = match horizontal {
            HorizontalAlign::Left => 0,
            HorizontalAlign::Right => 1,
            HorizontalAlign::Centre => 2,
        };
        let bits = (u32::from(width) << WIDTH_SHIFT)
            | (u32::from(numerator) << NUMERATOR_SHIFT)
            | (u32::from(denominator) << DENOMINATOR_SHIFT)
            | (vertical_bits << VERTICAL_SHIFT)
            | (horizontal_bits << HORIZONTAL_SHIFT)
            | (u32::from(dx) << DX_SHIFT)
            | (u32::from(dy) << DY_SHIFT);
        let [low, middle, high, _] = bits.to_le_bytes();
        Some(Self {
            scale: GeometryScale::from_scale(scale),
            packed: [low, middle, high],
        })
    }

    /// The geometry of the top-left cell (`dx` and `dy` both 0) of the block
    /// that `sizing` describes, `width` scaled cells wide before scaling (see
    /// [`MulticellGeometry::new`]). `None` when `width` is not 1 to 7.
    #[must_use]
    pub fn origin(sizing: TextSizing, width: u8) -> Option<Self> {
        Self::new(
            sizing.scale,
            width,
            sizing.fractional,
            sizing.vertical,
            sizing.horizontal,
            0,
            0,
        )
    }

    /// The geometry of the sibling cell at `dx` and `dy` in the same block, or
    /// `None` when that offset is outside the block.
    #[must_use]
    pub fn with_offset(self, dx: u8, dy: u8) -> Option<Self> {
        Self::new(
            self.scale(),
            self.width(),
            self.fractional(),
            self.vertical(),
            self.horizontal(),
            dx,
            dy,
        )
    }

    /// The 28 bits that make the geometry, as one `u32`, for serialisation:
    /// the scale in the low byte, then the 24 packed bits.
    #[must_use]
    pub const fn to_bits(self) -> u32 {
        u32::from_le_bytes([
            self.scale.get(),
            self.packed[0],
            self.packed[1],
            self.packed[2],
        ])
    }

    /// The geometry [`MulticellGeometry::to_bits`] returned `bits` for, or
    /// `None` when `bits` is not the encoding of a valid geometry: a scale
    /// outside 1 to 7, a width outside 1 to 7, an improper fraction, an
    /// alignment above 2, or an offset outside the block.
    #[must_use]
    pub fn from_bits(bits: u32) -> Option<Self> {
        use geometry_bits::{
            ALIGN_MASK, DENOMINATOR_SHIFT, DX_MASK, DX_SHIFT, DY_MASK, DY_SHIFT, FRACTION_MASK,
            HORIZONTAL_SHIFT, NUMERATOR_SHIFT, VERTICAL_SHIFT, WIDTH_MASK, WIDTH_SHIFT,
        };

        let [scale_byte, low, middle, high] = bits.to_le_bytes();
        let scale = TextScale::new(scale_byte)?;
        let packed = u32::from_le_bytes([low, middle, high, 0]);
        let field = |shift: u32, mask: u32| u8::try_from((packed >> shift) & mask).ok();

        let width = field(WIDTH_SHIFT, WIDTH_MASK)?;
        let numerator = field(NUMERATOR_SHIFT, FRACTION_MASK)?;
        let denominator = field(DENOMINATOR_SHIFT, FRACTION_MASK)?;
        let fractional = if numerator == 0 && denominator == 0 {
            None
        } else {
            Some(FractionalScale::new(numerator, denominator)?)
        };
        let vertical = match field(VERTICAL_SHIFT, ALIGN_MASK)? {
            0 => VerticalAlign::Top,
            1 => VerticalAlign::Bottom,
            2 => VerticalAlign::Centre,
            _ => return None,
        };
        let horizontal = match field(HORIZONTAL_SHIFT, ALIGN_MASK)? {
            0 => HorizontalAlign::Left,
            1 => HorizontalAlign::Right,
            2 => HorizontalAlign::Centre,
            _ => return None,
        };
        let dx = field(DX_SHIFT, DX_MASK)?;
        let dy = field(DY_SHIFT, DY_MASK)?;

        Self::new(scale, width, fractional, vertical, horizontal, dx, dy)
    }

    /// The scale of the block.
    #[must_use]
    pub fn scale(self) -> TextScale {
        // The scale byte holds only 1 to 7, so clamping changes nothing.
        TextScale::clamped(u32::from(self.scale.get()))
    }

    /// The width of the block in scaled cells before scaling, 1 to 7.
    #[must_use]
    pub fn width(self) -> u8 {
        self.field(geometry_bits::WIDTH_SHIFT, geometry_bits::WIDTH_MASK)
    }

    /// The columns the whole block covers: the scale times the width, 1 to 49.
    #[must_use]
    pub fn columns(self) -> usize {
        usize::from(self.scale.get()) * usize::from(self.width())
    }

    /// The rows the whole block covers: the scale.
    #[must_use]
    pub fn rows(self) -> usize {
        usize::from(self.scale.get())
    }

    /// The column offset of this cell inside the block, 0 to 48.
    #[must_use]
    pub fn dx(self) -> u8 {
        self.field(geometry_bits::DX_SHIFT, geometry_bits::DX_MASK)
    }

    /// The row offset of this cell inside the block, 0 to 6.
    #[must_use]
    pub fn dy(self) -> u8 {
        self.field(geometry_bits::DY_SHIFT, geometry_bits::DY_MASK)
    }

    /// The fractional scale of the block, if it has one.
    #[must_use]
    pub fn fractional(self) -> Option<FractionalScale> {
        let numerator = self.field(geometry_bits::NUMERATOR_SHIFT, geometry_bits::FRACTION_MASK);
        let denominator = self.field(
            geometry_bits::DENOMINATOR_SHIFT,
            geometry_bits::FRACTION_MASK,
        );
        FractionalScale::new(numerator, denominator)
    }

    /// The vertical alignment of the block.
    #[must_use]
    pub fn vertical(self) -> VerticalAlign {
        VerticalAlign::from_clamped(u32::from(
            self.field(geometry_bits::VERTICAL_SHIFT, geometry_bits::ALIGN_MASK),
        ))
    }

    /// The horizontal alignment of the block.
    #[must_use]
    pub fn horizontal(self) -> HorizontalAlign {
        HorizontalAlign::from_clamped(u32::from(
            self.field(geometry_bits::HORIZONTAL_SHIFT, geometry_bits::ALIGN_MASK),
        ))
    }

    /// Whether this is the block's top-left cell (`dx` and `dy` both 0), the
    /// one cell of a block that stands for the block's text.
    #[must_use]
    pub fn is_origin(self) -> bool {
        self.dx() == 0 && self.dy() == 0
    }

    /// A packed field of the 24 bits.
    ///
    /// Every field is at most six bits wide, so the masked value always fits
    /// a `u8`; the fallback of 0 is not reachable.
    fn field(self, shift: u32, mask: u32) -> u8 {
        let packed = u32::from_le_bytes([self.packed[0], self.packed[1], self.packed[2], 0]);
        u8::try_from((packed >> shift) & mask).unwrap_or(0)
    }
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

    fn geometry(scale: u8, width: u8, dx: u8, dy: u8) -> Option<MulticellGeometry> {
        MulticellGeometry::new(
            TextScale::new(scale)?,
            width,
            None,
            VerticalAlign::Top,
            HorizontalAlign::Left,
            dx,
            dy,
        )
    }

    #[test]
    fn geometry_is_four_bytes_with_a_niche() {
        assert_eq!(size_of::<MulticellGeometry>(), 4);
        assert_eq!(
            size_of::<Option<MulticellGeometry>>(),
            4,
            "the scale byte must leave room for a niche"
        );
    }

    #[test]
    fn unit_block_is_the_geometry_of_an_unscaled_one_column_block() {
        assert_eq!(Some(MulticellGeometry::UNIT_BLOCK), geometry(1, 1, 0, 0));
        assert_eq!(
            MulticellGeometry::from_bits(MulticellGeometry::UNIT_BLOCK.to_bits()),
            Some(MulticellGeometry::UNIT_BLOCK)
        );
    }

    #[test]
    fn geometry_refuses_a_width_outside_one_to_seven() {
        assert_eq!(geometry(1, 0, 0, 0), None);
        assert!(geometry(1, 1, 0, 0).is_some());
        assert!(geometry(1, 7, 0, 0).is_some());
        assert_eq!(geometry(1, 8, 0, 0), None);
    }

    #[test]
    fn geometry_refuses_an_offset_outside_the_block() {
        // A block of scale 3 and width 2 is 6 columns by 3 rows.
        assert!(geometry(3, 2, 5, 2).is_some());
        assert_eq!(geometry(3, 2, 6, 0), None);
        assert_eq!(geometry(3, 2, 0, 3), None);
        // The largest block is 49 columns by 7 rows.
        assert!(geometry(7, 7, 48, 6).is_some());
        assert_eq!(geometry(7, 7, 49, 0), None);
        assert_eq!(geometry(7, 7, 0, 7), None);
    }

    #[test]
    fn geometry_accessors_return_what_was_given() {
        let fraction = FractionalScale::new(3, 5);
        let geometry = MulticellGeometry::new(
            TextScale::new(4).unwrap(),
            3,
            fraction,
            VerticalAlign::Centre,
            HorizontalAlign::Right,
            9,
            2,
        )
        .unwrap();
        assert_eq!(geometry.scale().get(), 4);
        assert_eq!(geometry.width(), 3);
        assert_eq!(geometry.columns(), 12);
        assert_eq!(geometry.rows(), 4);
        assert_eq!(geometry.dx(), 9);
        assert_eq!(geometry.dy(), 2);
        assert_eq!(geometry.fractional(), fraction);
        assert_eq!(geometry.vertical(), VerticalAlign::Centre);
        assert_eq!(geometry.horizontal(), HorizontalAlign::Right);
        assert!(!geometry.is_origin());
    }

    #[test]
    fn geometry_without_a_fraction_reads_back_none() {
        let geometry = geometry(2, 1, 0, 0).unwrap();
        assert_eq!(geometry.fractional(), None);
        assert!(geometry.is_origin());
    }

    #[test]
    fn geometry_origin_takes_the_sizing_and_the_resolved_width() {
        let sizing = TextSizing {
            scale: TextScale::new(2).unwrap(),
            width: ExplicitWidth::NATURAL,
            fractional: FractionalScale::new(1, 2),
            vertical: VerticalAlign::Bottom,
            horizontal: HorizontalAlign::Centre,
        };
        let origin = MulticellGeometry::origin(sizing, 2).unwrap();
        assert_eq!(origin.scale(), sizing.scale);
        assert_eq!(origin.width(), 2);
        assert_eq!(origin.fractional(), sizing.fractional);
        assert_eq!(origin.vertical(), VerticalAlign::Bottom);
        assert_eq!(origin.horizontal(), HorizontalAlign::Centre);
        assert!(origin.is_origin());
        assert_eq!(MulticellGeometry::origin(sizing, 0), None);
    }

    #[test]
    fn geometry_with_offset_keeps_the_block_and_moves_the_cell() {
        let origin = MulticellGeometry::new(
            TextScale::new(2).unwrap(),
            2,
            FractionalScale::new(1, 3),
            VerticalAlign::Bottom,
            HorizontalAlign::Left,
            0,
            0,
        )
        .unwrap();
        let sibling = origin.with_offset(3, 1).unwrap();
        assert_eq!((sibling.dx(), sibling.dy()), (3, 1));
        assert_eq!(sibling.scale(), origin.scale());
        assert_eq!(sibling.width(), origin.width());
        assert_eq!(sibling.fractional(), origin.fractional());
        assert_eq!(sibling.vertical(), origin.vertical());
        assert_eq!(sibling.with_offset(0, 0), Some(origin));
        assert_eq!(origin.with_offset(4, 0), None, "a 4-column block ends at 3");
        assert_eq!(origin.with_offset(0, 2), None, "a 2-row block ends at 1");
    }

    #[test]
    fn geometry_bits_round_trip_for_every_block_shape() {
        let fractions = [
            None,
            FractionalScale::new(1, 2),
            FractionalScale::new(14, 15),
        ];
        let verticals = [
            VerticalAlign::Top,
            VerticalAlign::Bottom,
            VerticalAlign::Centre,
        ];
        let horizontals = [
            HorizontalAlign::Left,
            HorizontalAlign::Right,
            HorizontalAlign::Centre,
        ];
        let mut count = 0usize;
        for scale in 1..=7u8 {
            for width in 1..=7u8 {
                for dx in 0..scale * width {
                    for dy in 0..scale {
                        let fraction = fractions[usize::from(dx) % fractions.len()];
                        let vertical = verticals[usize::from(dy) % verticals.len()];
                        let horizontal = horizontals[usize::from(dx) % horizontals.len()];
                        let original = MulticellGeometry::new(
                            TextScale::new(scale).unwrap(),
                            width,
                            fraction,
                            vertical,
                            horizontal,
                            dx,
                            dy,
                        )
                        .unwrap();
                        assert_eq!(
                            MulticellGeometry::from_bits(original.to_bits()),
                            Some(original)
                        );
                        count += 1;
                    }
                }
            }
        }
        assert!(count > 1000, "the sweep covered {count} cells");
    }

    #[test]
    fn geometry_from_bits_refuses_an_invalid_encoding() {
        let valid = geometry(2, 3, 5, 1).unwrap().to_bits();
        assert!(MulticellGeometry::from_bits(valid).is_some());

        // Scale byte outside 1 to 7.
        assert_eq!(MulticellGeometry::from_bits(valid & !0xFF), None);
        assert_eq!(MulticellGeometry::from_bits((valid & !0xFF) | 8), None);
        // Width 0.
        assert_eq!(MulticellGeometry::from_bits(valid & !(0b111 << 8)), None);
        // Numerator without a denominator, and an improper fraction.
        assert_eq!(MulticellGeometry::from_bits(valid | (1 << 11)), None);
        assert_eq!(
            MulticellGeometry::from_bits(valid | (3 << 11) | (3 << 15)),
            None
        );
        // Alignment value 3.
        assert_eq!(MulticellGeometry::from_bits(valid | (0b11 << 19)), None);
        assert_eq!(MulticellGeometry::from_bits(valid | (0b11 << 21)), None);
        // Offsets outside the 6-column, 2-row block.
        assert_eq!(
            MulticellGeometry::from_bits(valid | (0b11_1111 << 23)),
            None
        );
        assert_eq!(MulticellGeometry::from_bits(valid | (0b111 << 29)), None);
    }

    #[test]
    fn geometry_from_bits_survives_arbitrary_input_and_accepts_only_its_own_output() {
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut accepted = 0usize;
        for _ in 0..200_000 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let bits = u32::try_from(state >> 32).unwrap();
            if let Some(geometry) = MulticellGeometry::from_bits(bits) {
                assert_eq!(geometry.to_bits(), bits, "{bits:#x}");
                accepted += 1;
            }
        }
        // Some random words are valid, most are not.
        assert!(accepted > 0 && accepted < 200_000);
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
