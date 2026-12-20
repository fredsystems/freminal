// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Parsing of OSC 66, the kitty text sizing sequence.
//!
//! See <https://sw.kovidgoyal.net/kitty/text-sizing-protocol/>. The body is
//! `66 ; metadata ; text`, with the terminator already stripped. The parser
//! works on the raw body: the text may itself contain `;`, so the body is split
//! at the first two `;` only.
//!
//! Metadata is a `:`-separated list of `key=value` pairs; the keys are `s`,
//! `w`, `n`, `d`, `v` and `h`. The rules:
//!
//! - Empty metadata is valid and means every default.
//! - An unknown key, an item with no `=`, an empty or non-numeric value, a
//!   number that does not fit a `u32`, or more than [`MAX_TEXT_SIZING_KEYS`]
//!   items drops the whole sequence.
//! - A key given twice takes its last value.
//! - A number that parses but is out of range is clamped into range (see
//!   [`freminal_common::buffer_states::text_sizing`]). A fraction that is not
//!   proper (`d <= n`, or exactly one of them zero) is no fraction.
//! - A body with no second `;` has no text field, and empty text has nothing
//!   to draw; either produces no output.
//! - Text that is over its cap, is not UTF-8 or holds a control character
//!   drops the whole sequence.
//!
//! Everything dropped is logged at `debug!` with the reason and the body's
//! length, never the metadata or the text.

use freminal_common::buffer_states::osc::AnsiOscType;
use freminal_common::buffer_states::terminal_output::TerminalOutput;
use freminal_common::buffer_states::text_sizing::{
    ExplicitWidth, FractionalScale, HorizontalAlign, MAX_TEXT_SIZING_TEXT_BYTES, TextScale,
    TextSizing, TextSizingText, TextSizingTextError, VerticalAlign,
};
use freminal_common::key_value::{KeyValueItem, KeyValueSeparator, tokenize};

/// Maximum size of the metadata field of an OSC 66 sequence, in bytes.
///
/// The longest valid metadata is under 40 bytes (`s=7:w=7:n=14:d=15:v=2:h=2`);
/// the rest is headroom for keys a later protocol revision may add.
pub const MAX_TEXT_SIZING_METADATA_BYTES: usize = 256;

/// Maximum number of `key=value` items read from the metadata of an OSC 66
/// sequence. A sequence with more is dropped. Six keys exist; the rest of the
/// allowance covers a key given more than once.
pub const MAX_TEXT_SIZING_KEYS: usize = 16;

/// The most bytes the OSC number of an OSC 66 body may take.
///
/// The number is read as a `u16`, which accepts a leading `+` and any count of
/// leading zeros, so `0066` and `+66` are OSC 66 too. Sixteen bytes is a `+` and
/// fifteen digits:
/// `66` with thirteen zeros of padding, far more than any real sender writes.
/// The allowance is fixed, so the cap below stays a constant however the
/// number is padded; a number longer than this eats into the metadata and text
/// room and can push a sequence over the cap.
pub const MAX_OSC_TEXT_SIZING_NUMBER_BYTES: usize = 16;

/// The bytes of an OSC 66 body that are neither metadata nor text: the number
/// (at most [`MAX_OSC_TEXT_SIZING_NUMBER_BYTES`]), the `;` after it and the `;`
/// that ends the metadata.
pub const OSC_TEXT_SIZING_SELECTOR_BYTES: usize = MAX_OSC_TEXT_SIZING_NUMBER_BYTES + ";;".len();

/// Maximum size of the body of an OSC 66 sequence, in bytes: the selector,
/// the largest metadata and the largest text.
pub const MAX_OSC_TEXT_SIZING_BYTES: usize =
    OSC_TEXT_SIZING_SELECTOR_BYTES + MAX_TEXT_SIZING_METADATA_BYTES + MAX_TEXT_SIZING_TEXT_BYTES;

/// Why a sequence produced nothing. Only logged, and only by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rejection {
    /// There is no `;` after the metadata, so no text field.
    NoTextField,
    /// The metadata is over [`MAX_TEXT_SIZING_METADATA_BYTES`].
    MetadataTooLong,
    /// The metadata is malformed.
    InvalidMetadata,
    /// The text is unacceptable.
    Text(TextSizingTextError),
}

/// The metadata values as read, before they are pulled into range.
struct RawMetadata {
    scale: u32,
    width: u32,
    numerator: u32,
    denominator: u32,
    vertical: u32,
    horizontal: u32,
}

impl RawMetadata {
    const fn defaults() -> Self {
        Self {
            scale: 1,
            width: 0,
            numerator: 0,
            denominator: 0,
            vertical: 0,
            horizontal: 0,
        }
    }

    /// Read `metadata`, or `None` if the sequence must be dropped.
    fn parse(metadata: &[u8]) -> Option<Self> {
        let mut raw = Self::defaults();
        for item in tokenize(metadata, KeyValueSeparator::Colon, MAX_TEXT_SIZING_KEYS) {
            let KeyValueItem::Pair { key, value } = item.ok()? else {
                return None;
            };
            let value = parse_u32(value)?;
            match key {
                b"s" => raw.scale = value,
                b"w" => raw.width = value,
                b"n" => raw.numerator = value,
                b"d" => raw.denominator = value,
                b"v" => raw.vertical = value,
                b"h" => raw.horizontal = value,
                _ => return None,
            }
        }
        Some(raw)
    }

    fn into_sizing(self) -> TextSizing {
        TextSizing {
            scale: TextScale::clamped(self.scale),
            width: ExplicitWidth::clamped(self.width),
            fractional: FractionalScale::from_clamped(self.numerator, self.denominator),
            vertical: VerticalAlign::from_clamped(self.vertical),
            horizontal: HorizontalAlign::from_clamped(self.horizontal),
        }
    }
}

/// `value` as a `u32` if it is one or more ASCII digits that fit.
fn parse_u32(value: &[u8]) -> Option<u32> {
    if value.is_empty() || !value.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(value).ok()?.parse().ok()
}

/// Split and validate the body of an OSC 66 sequence (`66;metadata;text`).
fn parse_text_sizing(raw_params: &[u8]) -> Result<(TextSizing, TextSizingText), Rejection> {
    let after_number = raw_params
        .iter()
        .position(|b| *b == b';')
        .and_then(|sep| raw_params.get(sep + 1..))
        .unwrap_or_default();
    let (metadata, text) = after_number
        .iter()
        .position(|b| *b == b';')
        .and_then(|sep| Some((after_number.get(..sep)?, after_number.get(sep + 1..)?)))
        .ok_or(Rejection::NoTextField)?;

    if metadata.len() > MAX_TEXT_SIZING_METADATA_BYTES {
        return Err(Rejection::MetadataTooLong);
    }
    let sizing = RawMetadata::parse(metadata)
        .ok_or(Rejection::InvalidMetadata)?
        .into_sizing();
    let text = TextSizingText::from_bytes(text).map_err(Rejection::Text)?;
    Ok((sizing, text))
}

/// Handle OSC 66 from the raw body: push [`AnsiOscType::TextSizing`] for a
/// valid sequence, and nothing for any other.
pub(super) fn handle_osc_text_sizing(raw_params: &[u8], output: &mut Vec<TerminalOutput>) {
    match parse_text_sizing(raw_params) {
        Ok((sizing, text)) => {
            output.push(TerminalOutput::OscResponse(AnsiOscType::TextSizing(
                sizing, text,
            )));
        }
        Err(reason) => {
            tracing::debug!(
                "OSC 66 text sizing sequence ignored ({reason:?}): body length {}",
                raw_params.len()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::text_sizing::TextSizing;

    fn parse(body: &[u8]) -> Result<(TextSizing, TextSizingText), Rejection> {
        parse_text_sizing(body)
    }

    fn sizing_of(body: &[u8]) -> TextSizing {
        parse(body).expect("body should be accepted").0
    }

    /// `66;{metadata};x`.
    fn with_metadata(metadata: &str) -> Vec<u8> {
        format!("66;{metadata};x").into_bytes()
    }

    #[test]
    fn caps_are_consistent() {
        assert_eq!(MAX_TEXT_SIZING_TEXT_BYTES, 4096);
        assert_eq!(MAX_TEXT_SIZING_METADATA_BYTES, 256);
        assert_eq!(MAX_OSC_TEXT_SIZING_BYTES, 16 + 2 + 256 + 4096);
        assert!("s=7:w=7:n=14:d=15:v=2:h=2".len() < 40);
    }

    #[test]
    fn empty_metadata_is_all_defaults() {
        let (sizing, text) = parse(b"66;;hello").unwrap();
        assert_eq!(sizing, TextSizing::default());
        assert_eq!(text.as_str(), "hello");
    }

    #[test]
    fn every_key_is_read() {
        let sizing = sizing_of(b"66;s=3:w=2:n=1:d=2:v=2:h=1;x");
        assert_eq!(sizing.scale.get(), 3);
        assert_eq!(sizing.width.get(), 2);
        assert_eq!(sizing.fractional, FractionalScale::new(1, 2));
        assert_eq!(sizing.vertical, VerticalAlign::Centre);
        assert_eq!(sizing.horizontal, HorizontalAlign::Right);
    }

    #[test]
    fn scale_bounds() {
        for (value, expected) in [(0, 1), (1, 1), (7, 7), (8, 7), (4_294_967_295_u64, 7)] {
            let sizing = sizing_of(&with_metadata(&format!("s={value}")));
            assert_eq!(sizing.scale.get(), expected, "s={value}");
        }
    }

    #[test]
    fn width_bounds() {
        for (value, expected) in [(0, 0), (7, 7), (8, 7), (4_294_967_295_u64, 7)] {
            let sizing = sizing_of(&with_metadata(&format!("w={value}")));
            assert_eq!(sizing.width.get(), expected, "w={value}");
        }
    }

    #[test]
    fn numerator_and_denominator_bounds() {
        // d at its maximum and one past it, with a proper n.
        assert_eq!(
            sizing_of(&with_metadata("n=1:d=15")).fractional,
            FractionalScale::new(1, 15)
        );
        // 16 clamps to 15, so n=14 stays proper.
        assert_eq!(
            sizing_of(&with_metadata("n=14:d=16")).fractional,
            FractionalScale::new(14, 15)
        );
        // n at its maximum: 15 is never below d.
        assert_eq!(sizing_of(&with_metadata("n=15:d=15")).fractional, None);
        assert_eq!(sizing_of(&with_metadata("n=16:d=15")).fractional, None);
        assert_eq!(
            sizing_of(&with_metadata("n=4294967295:d=4294967295")).fractional,
            None
        );
    }

    #[test]
    fn alignment_bounds() {
        for (value, vertical, horizontal) in [
            (0, VerticalAlign::Top, HorizontalAlign::Left),
            (1, VerticalAlign::Bottom, HorizontalAlign::Right),
            (2, VerticalAlign::Centre, HorizontalAlign::Centre),
            (3, VerticalAlign::Centre, HorizontalAlign::Centre),
            (
                4_294_967_295_u32,
                VerticalAlign::Centre,
                HorizontalAlign::Centre,
            ),
        ] {
            let sizing = sizing_of(&with_metadata(&format!("v={value}:h={value}")));
            assert_eq!(sizing.vertical, vertical, "v={value}");
            assert_eq!(sizing.horizontal, horizontal, "h={value}");
        }
    }

    #[test]
    fn inconsistent_fraction_is_no_fraction() {
        for metadata in [
            "n=2:d=2", "n=3:d=2", "n=1:d=0", "n=0:d=2", "n=0:d=0", "n=2", "d=2",
        ] {
            let sizing = sizing_of(&with_metadata(metadata));
            assert_eq!(sizing.fractional, None, "{metadata}");
            // Everything else is untouched.
            assert_eq!(sizing.scale.get(), 1, "{metadata}");
        }
    }

    #[test]
    fn invalid_metadata_drops_the_whole_sequence() {
        for metadata in [
            "x=1",          // unknown key
            "s=2:x=1",      // unknown key after a good one
            "S=2",          // keys are case-sensitive
            "ss=2",         // multi-byte key
            "s",            // no `=`
            "s=2:w",        // no `=` after a good item
            "=2",           // empty key
            "s=",           // empty value
            "s=x",          // non-numeric
            "s=+2",         // sign
            "s=-2",         // sign
            "s=2.5",        // not an integer
            "s=4294967296", // does not fit a u32
            "s=99999999999999999999",
            "dark", // the legacy colour-scheme body
        ] {
            assert_eq!(
                parse(&with_metadata(metadata)).map(|_| ()),
                Err(Rejection::InvalidMetadata),
                "{metadata}"
            );
        }
    }

    #[test]
    fn duplicate_key_last_wins() {
        assert_eq!(sizing_of(&with_metadata("s=2:s=5")).scale.get(), 5);
        assert_eq!(sizing_of(&with_metadata("s=5:s=2")).scale.get(), 2);
    }

    #[test]
    fn empty_segments_in_metadata_are_skipped() {
        assert_eq!(sizing_of(&with_metadata(":s=2::w=1:")).scale.get(), 2);
    }

    #[test]
    fn item_count_cap_at_and_one_past() {
        let at_cap = vec!["s=2"; MAX_TEXT_SIZING_KEYS].join(":");
        assert!(parse(&with_metadata(&at_cap)).is_ok());
        let past_cap = vec!["s=2"; MAX_TEXT_SIZING_KEYS + 1].join(":");
        assert_eq!(
            parse(&with_metadata(&past_cap)).map(|_| ()),
            Err(Rejection::InvalidMetadata)
        );
    }

    #[test]
    fn metadata_byte_cap_at_and_one_past() {
        // Leading zeros keep one valid pair, so the cap is the only reason to refuse.
        let padded = |len: usize| format!("s={}2", "0".repeat(len - 3));
        let at_cap = padded(MAX_TEXT_SIZING_METADATA_BYTES);
        assert_eq!(at_cap.len(), MAX_TEXT_SIZING_METADATA_BYTES);
        assert_eq!(sizing_of(&with_metadata(&at_cap)).scale.get(), 2);

        let past_cap = padded(MAX_TEXT_SIZING_METADATA_BYTES + 1);
        assert_eq!(
            parse(&with_metadata(&past_cap)).map(|_| ()),
            Err(Rejection::MetadataTooLong)
        );
    }

    #[test]
    fn body_splits_at_the_first_two_semicolons() {
        let (sizing, text) = parse(b"66;s=2;a;b;c;;d").unwrap();
        assert_eq!(sizing.scale.get(), 2);
        assert_eq!(text.as_str(), "a;b;c;;d");
    }

    #[test]
    fn selector_form_does_not_change_the_split() {
        for body in [&b"066;s=2;hi"[..], b"+66;s=2;hi"] {
            let (sizing, text) = parse(body).unwrap();
            assert_eq!(sizing.scale.get(), 2);
            assert_eq!(text.as_str(), "hi");
        }
    }

    #[test]
    fn no_text_field_produces_nothing() {
        for body in [&b"66;s=2"[..], b"66;dark", b"66;", b"66", b""] {
            assert_eq!(
                parse(body).map(|_| ()),
                Err(Rejection::NoTextField),
                "{body:?}"
            );
        }
    }

    #[test]
    fn empty_text_produces_nothing() {
        for body in [&b"66;;"[..], b"66;s=2;"] {
            assert_eq!(
                parse(body).map(|_| ()),
                Err(Rejection::Text(TextSizingTextError::Empty)),
                "{body:?}"
            );
        }
    }

    #[test]
    fn control_characters_in_text_drop_the_sequence() {
        for text in ["a\u{0}b", "a\u{1b}b", "a\u{7f}b", "a\u{85}b", "a\tb"] {
            assert_eq!(
                parse(format!("66;;{text}").as_bytes()).map(|_| ()),
                Err(Rejection::Text(TextSizingTextError::ControlCharacter)),
                "{text:?}"
            );
        }
    }

    #[test]
    fn ill_formed_utf8_text_drops_the_sequence() {
        assert_eq!(
            parse(b"66;;a\xffb").map(|_| ()),
            Err(Rejection::Text(TextSizingTextError::NotUtf8))
        );
    }

    #[test]
    fn text_cap_at_and_one_past() {
        let mut at_cap = b"66;;".to_vec();
        at_cap.extend(std::iter::repeat_n(b'a', MAX_TEXT_SIZING_TEXT_BYTES));
        assert_eq!(
            parse(&at_cap).map(|(_, text)| text.len()),
            Ok(MAX_TEXT_SIZING_TEXT_BYTES)
        );

        let mut past_cap = b"66;;".to_vec();
        past_cap.extend(std::iter::repeat_n(b'a', MAX_TEXT_SIZING_TEXT_BYTES + 1));
        assert_eq!(
            parse(&past_cap).map(|_| ()),
            Err(Rejection::Text(TextSizingTextError::TooLong))
        );
    }

    #[test]
    fn handler_pushes_nothing_for_a_rejected_sequence() {
        let mut output = Vec::new();
        handle_osc_text_sizing(b"66;dark", &mut output);
        handle_osc_text_sizing(b"66;x=1;text", &mut output);
        handle_osc_text_sizing(b"66;s=2;", &mut output);
        assert_eq!(output.len(), 0);
        handle_osc_text_sizing(b"66;s=2;ok", &mut output);
        assert_eq!(output.len(), 1);
    }
}
