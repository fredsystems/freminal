// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Parsing of X11 colour specification strings (`rgb:R/G/B`, `rgbi:R/G/B`,
//! `#RGB`, `#RRGGBB`, `#RRRGGGBBB`, `#RRRRGGGGBBBB`, X11 colour names
//! such as `DarkSlateGray`, and the CSS Color 4 `oklch()` / `lab()` functions)
//! as used by OSC colour-setting sequences.

use super::transparent::TransparentOpacity;
use super::wide_gamut;
use super::x11_names::lookup_x11_name;
use conv2::{ConvUtil, RoundToNearest};
use thiserror::Error;

/// Reasons a colour specification string failed to parse.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum ColorSpecError {
    /// Nothing was left of the spec after trimming whitespace.
    #[error("empty colour specification")]
    Empty,
    /// The spec did not start with `#`, `rgb:`, `rgbi:`, `oklch(` or `lab(`, and is not a
    /// known X11 colour name.
    #[error("unrecognised colour name or specification format")]
    UnknownName,
    /// A `#` or `rgb:` channel contained a character that is not an ASCII hex digit.
    #[error("colour specification contains a non-hexadecimal digit")]
    InvalidHexDigit,
    /// A `#` spec had a digit count that is not 3, 6, 9 or 12.
    #[error("'#' colour specification has {len} hex digits; expected 3, 6, 9 or 12")]
    InvalidHexLength {
        /// Number of digits found after the `#`.
        len: usize,
    },
    /// An `rgb:` or `rgbi:` spec did not have exactly three `/`-separated channels.
    #[error("colour specification has {found} channels; expected 3")]
    WrongChannelCount {
        /// Number of `/`-separated channels found.
        found: usize,
    },
    /// An `rgb:` channel had zero or more than four hex digits.
    #[error("'rgb:' channel has {len} hex digits; expected 1 to 4")]
    InvalidChannelLength {
        /// Number of digits found in the offending channel.
        len: usize,
    },
    /// An `rgbi:` component was not a valid floating-point intensity.
    #[error("'rgbi:' component is not a valid intensity")]
    InvalidIntensity,
    /// An `oklch()` or `lab()` spec was malformed: the closing `)` was
    /// missing or not the final character, or the `/ alpha` part was empty.
    #[error("malformed 'oklch()' or 'lab()' colour specification")]
    InvalidWideGamut,
    /// An `oklch()` or `lab()` spec did not have exactly three colour
    /// components before the optional `/ alpha`.
    #[error("'oklch()' or 'lab()' has {found} components; expected 3")]
    WideGamutComponentCount {
        /// Number of components found before any `/`.
        found: usize,
    },
    /// An `oklch()` or `lab()` component (or alpha) was not a finite number,
    /// percentage or `none`, or carried a unit or percentage that is not
    /// allowed for that component.
    #[error("'oklch()' or 'lab()' component is not valid")]
    InvalidWideGamutComponent,
}

/// Parse an X11 color spec string to an RGB triple.
///
/// Leading and trailing ASCII whitespace is ignored, and the `rgb:` / `rgbi:`
/// prefixes and hex digits are matched case-insensitively.
///
/// Supported formats:
/// - `rgb:R/G/B` where R, G, B are 1–4 hex digits each (`XParseColor` format);
///   each channel is scaled to 8 bits with rounding (`f` and `ff` are both
///   full intensity, `0ff` is `0x10`)
/// - `rgbi:R/G/B` where R, G, B are floating-point intensities (optional sign,
///   digits with an optional decimal point, optional exponent; `inf` and `nan`
///   are rejected), clamped to `0.0..=1.0`
/// - `#RGB` (3 digits; fewer than 16 bits per channel are the most
///   significant bits, so `#3a7` is `30/a0/70`)
/// - `#RRGGBB`, `#RRRGGGBBB`, `#RRRRGGGGBBBB` (6, 9 or 12 digits; the top
///   byte of each channel is kept)
/// - `oklch(L C H)` and `lab(L a b)` (CSS Color 4): three components
///   separated by whitespace and/or commas, optionally followed by
///   `/ alpha`, which is validated but ignored.  Out-of-gamut colours are
///   gamut-mapped into sRGB. See the `wide_gamut` module for details.
/// - An X11 colour name from `rgb.txt` (e.g. `green`, `DarkSlateGray`,
///   `dark slate gray`), matched ASCII case-insensitively. Spaces are
///   significant; they are neither stripped nor collapsed.
///
/// # Errors
///
/// Returns a [`ColorSpecError`] describing why the string is not a
/// recognised colour spec.
pub fn parse_color_spec(spec: &str) -> Result<(u8, u8, u8), ColorSpecError> {
    let spec = spec.trim_matches(|c: char| c.is_ascii_whitespace());
    if spec.is_empty() {
        return Err(ColorSpecError::Empty);
    }

    // Prefix matching uses `str::get`, which returns `None` rather than
    // panicking when the range does not fall on a character boundary, so
    // attacker-controlled non-ASCII input is safe here.
    if let Some(rest) = strip_prefix_ignore_ascii_case(spec, "rgbi:") {
        return parse_rgbi(rest);
    }
    if let Some(rest) = strip_prefix_ignore_ascii_case(spec, "rgb:") {
        return parse_rgb(rest);
    }
    if let Some(hex) = spec.strip_prefix('#') {
        return parse_hash(hex);
    }
    if let Some(rest) = strip_prefix_ignore_ascii_case(spec, "oklch(") {
        return wide_gamut::parse_oklch(rest);
    }
    if let Some(rest) = strip_prefix_ignore_ascii_case(spec, "lab(") {
        return wide_gamut::parse_lab(rest);
    }
    // Not a prefix form: the only remaining valid spec is a colour name.
    lookup_x11_name(spec).ok_or(ColorSpecError::UnknownName)
}

/// Parse a colour spec that may carry kitty's `@alpha` suffix (`red@0.5`).
///
/// The text before the first `@` is parsed with [`parse_color_spec`]; the
/// suffix is discarded, because freminal draws these colours opaque. A spec
/// with nothing before the `@` is an error.
///
/// # Errors
///
/// Returns a [`ColorSpecError`] when the part before the `@` is not a
/// recognised colour spec.
pub fn parse_color_spec_ignoring_alpha(spec: &str) -> Result<(u8, u8, u8), ColorSpecError> {
    let colour = spec.split_once('@').map_or(spec, |(colour, _alpha)| colour);
    parse_color_spec(colour)
}

/// Parse a colour spec with kitty's optional `@alpha` suffix (`red@0.5`).
///
/// The text before the first `@` is parsed with [`parse_color_spec`]; an empty
/// colour part is an error. The text after it is the opacity:
///
/// - no `@`, or an alpha that is not a number in the colour-spec float
///   grammar (empty, `x`, `inf`, `nan`, `0.5@1`): the opacity follows the
///   window ([`TransparentOpacity::Window`]). Spaces around the alpha are
///   ignored, as kitty ignores them (`red@ 0.5 ` is `red@0.5`), but not tabs;
/// - a number: clamped to `-1.0..=1.0`; a negative value follows the window,
///   anything else is a fixed opacity. `1e999` overflows to infinity and
///   clamps to fully opaque; `-1e999` follows the window.
///
/// # Errors
///
/// Returns a [`ColorSpecError`] when the part before the `@` is not a
/// recognised colour spec.
pub fn parse_color_spec_with_alpha(
    spec: &str,
) -> Result<((u8, u8, u8), TransparentOpacity), ColorSpecError> {
    let Some((colour, alpha)) = spec.split_once('@') else {
        return Ok((parse_color_spec(spec)?, TransparentOpacity::Window));
    };
    let rgb = parse_color_spec(colour)?;
    let alpha = alpha.trim_matches(' ');
    let opacity = if is_float_grammar(alpha) {
        alpha
            .parse::<f64>()
            .map_or(TransparentOpacity::Window, TransparentOpacity::from_clamped)
    } else {
        TransparentOpacity::Window
    };
    Ok((rgb, opacity))
}

/// Strip `prefix` from the start of `s`, comparing ASCII case-insensitively.
fn strip_prefix_ignore_ascii_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    if head.eq_ignore_ascii_case(prefix) {
        s.get(prefix.len()..)
    } else {
        None
    }
}

/// Parse the part of an `rgb:` spec after the prefix.
fn parse_rgb(rest: &str) -> Result<(u8, u8, u8), ColorSpecError> {
    let parts: Vec<&str> = rest.split('/').collect();
    let [r, g, b] = parts.as_slice() else {
        return Err(ColorSpecError::WrongChannelCount { found: parts.len() });
    };
    Ok((rgb_channel(r)?, rgb_channel(g)?, rgb_channel(b)?))
}

/// Parse one `rgb:` channel of 1–4 hex digits.
fn rgb_channel(s: &str) -> Result<u8, ColorSpecError> {
    // Every byte must be an ASCII hex digit.  This also rejects signs (`+f`)
    // that `from_str_radix` would otherwise accept.
    if !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ColorSpecError::InvalidHexDigit);
    }
    if !(1..=4).contains(&s.len()) {
        return Err(ColorSpecError::InvalidChannelLength { len: s.len() });
    }
    scale_hex_channel(s).ok_or(ColorSpecError::InvalidHexDigit)
}

/// Parse the part of an `rgbi:` spec after the prefix.
fn parse_rgbi(rest: &str) -> Result<(u8, u8, u8), ColorSpecError> {
    let parts: Vec<&str> = rest.split('/').collect();
    let [r, g, b] = parts.as_slice() else {
        return Err(ColorSpecError::WrongChannelCount { found: parts.len() });
    };
    Ok((
        intensity_channel(r)?,
        intensity_channel(g)?,
        intensity_channel(b)?,
    ))
}

/// Whether `s` is a floating-point number in the grammar the colour
/// specification allows: an optional sign, digits with an optional decimal
/// point (at least one digit), and an optional exponent.
///
/// Rust's `f64` parser also accepts `inf`, `infinity` and `nan`, which are not
/// intensities, so the text is checked against the grammar first.
fn is_float_grammar(s: &str) -> bool {
    let unsigned = s.strip_prefix(['+', '-']).unwrap_or(s);
    let (mantissa, exponent) = unsigned.find(['e', 'E']).map_or((unsigned, None), |at| {
        (
            unsigned.get(..at).unwrap_or_default(),
            unsigned.get(at + 1..),
        )
    });
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits_only = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
    // A second '.' lands in `fraction` and fails `digits_only`.
    let mantissa_ok =
        digits_only(whole) && digits_only(fraction) && !(whole.is_empty() && fraction.is_empty());
    let exponent_ok = exponent.is_none_or(|exp| {
        let digits = exp.strip_prefix(['+', '-']).unwrap_or(exp);
        !digits.is_empty() && digits_only(digits)
    });
    mantissa_ok && exponent_ok
}

/// Parse one `rgbi:` intensity, clamp to `0.0..=1.0`, and scale to 8 bits.
fn intensity_channel(s: &str) -> Result<u8, ColorSpecError> {
    if !is_float_grammar(s) {
        return Err(ColorSpecError::InvalidIntensity);
    }
    let value: f64 = s.parse().map_err(|_| ColorSpecError::InvalidIntensity)?;
    if value.is_nan() {
        return Err(ColorSpecError::InvalidIntensity);
    }
    // `f64::round` rounds half away from zero.
    let scaled = (value.clamp(0.0, 1.0) * 255.0).round();
    scaled
        .approx_as_by::<u8, RoundToNearest>()
        .map_err(|_| ColorSpecError::InvalidIntensity)
}

/// Parse the part of a `#` spec after the `#`.
fn parse_hash(hex: &str) -> Result<(u8, u8, u8), ColorSpecError> {
    // Validate before any byte-offset slicing: the input is
    // attacker-controlled, and slicing inside a multi-byte character
    // would panic.  ASCII-only guarantees every byte is a char boundary.
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ColorSpecError::InvalidHexDigit);
    }
    let len = hex.len();
    match len {
        3 => {
            let nibble = |i: usize| -> Result<u8, ColorSpecError> {
                let v = hex
                    .get(i..=i)
                    .and_then(|d| u8::from_str_radix(d, 16).ok())
                    .ok_or(ColorSpecError::InvalidHexDigit)?;
                // Fewer than 16 bits per channel are the most significant
                // bits: 0xA -> 0xA0.
                Ok(v << 4)
            };
            Ok((nibble(0)?, nibble(1)?, nibble(2)?))
        }
        6 | 9 | 12 => {
            let width = len / 3;
            // Keep the top byte (first two digits) of each channel.
            let top_byte = |channel: usize| -> Result<u8, ColorSpecError> {
                let start = channel * width;
                hex.get(start..start + 2)
                    .and_then(|d| u8::from_str_radix(d, 16).ok())
                    .ok_or(ColorSpecError::InvalidHexDigit)
            };
            Ok((top_byte(0)?, top_byte(1)?, top_byte(2)?))
        }
        _ => Err(ColorSpecError::InvalidHexLength { len }),
    }
}

/// Scale a 1–4 hex-digit channel value to 8-bit.
///
/// An `rgb:` channel of `n` digits is a fraction of its own maximum
/// (`16^n - 1`), so it is scaled to `0..=255` with rounding:
/// `round(v * 255 / max)`, in integer arithmetic as `(v * 255 + max / 2) / max`.
/// A 2-digit channel is its own 8-bit value. For example `f` → 0xff,
/// `0ff` → 0x10, `8000` → 0x80.
///
/// Returns `None` for any non-hex byte (a leading `+` or `-` included, which
/// `from_str_radix` alone would accept or misreport), for an empty string and
/// for more than four digits.
fn scale_hex_channel(s: &str) -> Option<u8> {
    if !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let max: u32 = match s.len() {
        1 => 0xf,
        2 => 0xff,
        3 => 0xfff,
        4 => 0xffff,
        _ => return None,
    };
    let v = u32::from_str_radix(s, 16).ok()?;
    let scaled = (v * 255 + max / 2) / max;
    u8::try_from(scaled).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::UnitOpacity;

    fn fixed(value: f32) -> TransparentOpacity {
        TransparentOpacity::Fixed(UnitOpacity::new(value).expect("opacity in 0.0..=1.0"))
    }
    use proptest::prelude::*;

    const RED: (u8, u8, u8) = (255, 0, 0);

    #[test]
    fn with_alpha_no_suffix_follows_the_window() {
        assert_eq!(
            parse_color_spec_with_alpha("red"),
            Ok((RED, TransparentOpacity::Window))
        );
    }

    #[test]
    fn with_alpha_numeric_suffix_is_a_fixed_opacity() {
        assert_eq!(
            parse_color_spec_with_alpha("red@0.5"),
            Ok((RED, fixed(0.5)))
        );
        assert_eq!(
            parse_color_spec_with_alpha("#00ff00@0.3"),
            Ok(((0, 255, 0), fixed(0.3)))
        );
        assert_eq!(parse_color_spec_with_alpha("red@.5"), Ok((RED, fixed(0.5))));
        assert_eq!(
            parse_color_spec_with_alpha("red@1e-1"),
            Ok((RED, fixed(0.1)))
        );
    }

    #[test]
    fn with_alpha_negative_follows_the_window() {
        assert_eq!(
            parse_color_spec_with_alpha("rgb:12/34/56@-1"),
            Ok(((0x12, 0x34, 0x56), TransparentOpacity::Window))
        );
        assert_eq!(
            parse_color_spec_with_alpha("red@-0.5"),
            Ok((RED, TransparentOpacity::Window))
        );
        assert_eq!(
            parse_color_spec_with_alpha("red@-1e999"),
            Ok((RED, TransparentOpacity::Window))
        );
    }

    #[test]
    fn with_alpha_large_values_clamp_to_opaque() {
        assert_eq!(parse_color_spec_with_alpha("red@2"), Ok((RED, fixed(1.0))));
        assert_eq!(
            parse_color_spec_with_alpha("red@1e999"),
            Ok((RED, fixed(1.0)))
        );
    }

    #[test]
    fn with_alpha_non_numeric_suffix_follows_the_window() {
        for spec in [
            "red@",
            "red@x",
            "red@\t0.5",
            "red@inf",
            "red@nan",
            "red@0.5@1",
        ] {
            assert_eq!(
                parse_color_spec_with_alpha(spec),
                Ok((RED, TransparentOpacity::Window)),
                "{spec}"
            );
        }
    }

    #[test]
    fn with_alpha_ignores_spaces_around_the_number_but_not_inside_it() {
        for spec in ["red@ 0.5", "red@0.5 ", "red@   0.5  "] {
            assert_eq!(
                parse_color_spec_with_alpha(spec),
                Ok((RED, fixed(0.5))),
                "{spec:?}"
            );
        }
        for spec in ["red@0. 5", "red@ ", "red@ x "] {
            assert_eq!(
                parse_color_spec_with_alpha(spec),
                Ok((RED, TransparentOpacity::Window)),
                "{spec:?}"
            );
        }
    }

    #[test]
    fn with_alpha_bad_colour_part_is_an_error() {
        assert_eq!(
            parse_color_spec_with_alpha("@0.5"),
            Err(ColorSpecError::Empty)
        );
        assert_eq!(
            parse_color_spec_with_alpha("nonsense@0.5"),
            Err(ColorSpecError::UnknownName)
        );
    }

    #[test]
    fn alpha_suffix_is_discarded() {
        assert_eq!(parse_color_spec_ignoring_alpha("red@0.5"), Ok((255, 0, 0)));
        assert_eq!(
            parse_color_spec_ignoring_alpha("#ff0000@0.3"),
            Ok((255, 0, 0))
        );
        assert_eq!(
            parse_color_spec_ignoring_alpha("rgb:ff/80/00@1"),
            Ok((0xff, 0x80, 0x00))
        );
    }

    #[test]
    fn alpha_suffix_alone_is_an_error() {
        assert_eq!(
            parse_color_spec_ignoring_alpha("@0.5"),
            Err(ColorSpecError::Empty)
        );
        assert_eq!(
            parse_color_spec_ignoring_alpha("@"),
            Err(ColorSpecError::Empty)
        );
    }

    #[test]
    fn no_alpha_suffix_behaves_like_parse_color_spec() {
        for spec in ["red", "#ff8000", "rgb:f/8/0", "notacolor", "", "  ", "#12"] {
            assert_eq!(
                parse_color_spec_ignoring_alpha(spec),
                parse_color_spec(spec),
                "{spec:?}"
            );
        }
    }

    #[test]
    fn only_the_first_at_splits_the_spec() {
        assert_eq!(
            parse_color_spec_ignoring_alpha("red@0.5@x"),
            Ok((255, 0, 0))
        );
    }

    #[test]
    fn parse_color_spec_valid_formats_still_parse() {
        assert_eq!(parse_color_spec("#ff8000"), Ok((0xff, 0x80, 0x00)));
        assert_eq!(parse_color_spec("#abc"), Ok((0xa0, 0xb0, 0xc0)));
        assert_eq!(parse_color_spec("rgb:ff/80/00"), Ok((0xff, 0x80, 0x00)));
        assert_eq!(parse_color_spec("rgb:f/8/0"), Ok((0xff, 0x88, 0x00)));
        assert_eq!(
            parse_color_spec("rgb:ffff/8000/0000"),
            Ok((0xff, 0x80, 0x00))
        );
    }

    #[test]
    fn parse_color_spec_rgb_three_digit_channels() {
        // 0xabc >> 4 = 0xab, 0x123 >> 4 = 0x12, 0xfff >> 4 = 0xff
        assert_eq!(parse_color_spec("rgb:abc/123/fff"), Ok((0xab, 0x12, 0xff)));
    }

    #[test]
    fn parse_color_spec_rgb_one_three_and_four_digit_channels_are_scaled_with_rounding() {
        // 1 digit: v * 17.
        assert_eq!(parse_color_spec("rgb:f/8/0"), Ok((0xff, 0x88, 0x00)));
        // 3 digits: round(v * 255 / 4095).
        assert_eq!(parse_color_spec("rgb:0ff/0/0"), Ok((0x10, 0, 0)));
        assert_eq!(parse_color_spec("rgb:000/fff/800"), Ok((0, 0xff, 0x80)));
        // 4 digits: round(v * 255 / 65535).
        assert_eq!(parse_color_spec("rgb:0000/ffff/8000"), Ok((0, 0xff, 0x80)));
        assert_eq!(parse_color_spec("rgb:00ff/0080/0001"), Ok((1, 0, 0)));
    }

    #[test]
    fn scale_hex_channel_rounds_to_the_nearest_eight_bit_value() {
        // 3 digits: 8 -> 0.49 rounds down, 9 -> 0.56 rounds up.
        assert_eq!(scale_hex_channel("008"), Some(0));
        assert_eq!(scale_hex_channel("009"), Some(1));
        // 4 digits: 0x80 is exactly half a step.
        assert_eq!(scale_hex_channel("0080"), Some(0));
        assert_eq!(scale_hex_channel("0081"), Some(1));
        // Every width maps its maximum to 255 and zero to zero.
        for max in ["f", "ff", "fff", "ffff"] {
            assert_eq!(scale_hex_channel(max), Some(0xff), "{max}");
        }
        for zero in ["0", "00", "000", "0000"] {
            assert_eq!(scale_hex_channel(zero), Some(0), "{zero}");
        }
    }

    #[test]
    fn parse_color_spec_hash_three_digits_are_the_most_significant_bits() {
        assert_eq!(parse_color_spec("#3a7"), Ok((0x30, 0xa0, 0x70)));
        assert_eq!(parse_color_spec("#fff"), Ok((0xf0, 0xf0, 0xf0)));
        assert_eq!(parse_color_spec("#000"), Ok((0, 0, 0)));
    }

    #[test]
    fn parse_color_spec_hash_nine_digits_keeps_top_byte() {
        assert_eq!(parse_color_spec("#abcabcdef"), Ok((0xab, 0xab, 0xde)));
    }

    #[test]
    fn parse_color_spec_hash_twelve_digits_keeps_top_byte() {
        assert_eq!(parse_color_spec("#123456789abc"), Ok((0x12, 0x56, 0x9a)));
    }

    #[test]
    fn parse_color_spec_hash_bad_lengths() {
        assert_eq!(
            parse_color_spec("#1234"),
            Err(ColorSpecError::InvalidHexLength { len: 4 })
        );
        assert_eq!(
            parse_color_spec("#"),
            Err(ColorSpecError::InvalidHexLength { len: 0 })
        );
        assert_eq!(
            parse_color_spec("#1234567"),
            Err(ColorSpecError::InvalidHexLength { len: 7 })
        );
        assert_eq!(
            parse_color_spec("#1234567890123"),
            Err(ColorSpecError::InvalidHexLength { len: 13 })
        );
    }

    #[test]
    fn parse_color_spec_prefixes_are_case_insensitive() {
        assert_eq!(parse_color_spec("RGB:ff/00/80"), Ok((0xff, 0x00, 0x80)));
        assert_eq!(parse_color_spec("Rgb:ff/00/80"), Ok((0xff, 0x00, 0x80)));
        assert_eq!(parse_color_spec("Rgbi:1/0/0"), Ok((0xff, 0x00, 0x00)));
        assert_eq!(parse_color_spec("RGBI:0/1/0"), Ok((0x00, 0xff, 0x00)));
    }

    #[test]
    fn parse_color_spec_hex_digits_are_case_insensitive() {
        assert_eq!(parse_color_spec("#FF8000"), Ok((0xff, 0x80, 0x00)));
        assert_eq!(parse_color_spec("#aBc"), Ok((0xa0, 0xb0, 0xc0)));
        assert_eq!(parse_color_spec("rgb:FF/Ab/cD"), Ok((0xff, 0xab, 0xcd)));
    }

    #[test]
    fn parse_color_spec_trims_ascii_whitespace() {
        assert_eq!(parse_color_spec("  #ff8000\t"), Ok((0xff, 0x80, 0x00)));
        assert_eq!(
            parse_color_spec("\n rgb:ff/80/00 \r"),
            Ok((0xff, 0x80, 0x00))
        );
        assert_eq!(parse_color_spec(" rgbi:1/0/0 "), Ok((0xff, 0, 0)));
    }

    #[test]
    fn parse_color_spec_empty_and_blank() {
        assert_eq!(parse_color_spec(""), Err(ColorSpecError::Empty));
        assert_eq!(parse_color_spec("   "), Err(ColorSpecError::Empty));
    }

    #[test]
    fn parse_color_spec_unknown_name() {
        assert_eq!(
            parse_color_spec("notacolor"),
            Err(ColorSpecError::UnknownName)
        );
        assert_eq!(
            parse_color_spec("rgbx:1/2/3"),
            Err(ColorSpecError::UnknownName)
        );
    }

    #[test]
    fn parse_color_spec_x11_names() {
        assert_eq!(parse_color_spec("green"), Ok((0, 255, 0)));
        assert_eq!(parse_color_spec("gray"), Ok((190, 190, 190)));
        assert_eq!(parse_color_spec("grey"), Ok((190, 190, 190)));
        assert_eq!(parse_color_spec("web gray"), Ok((128, 128, 128)));
        assert_eq!(parse_color_spec("rebeccapurple"), Ok((102, 51, 153)));
        assert_eq!(parse_color_spec("navy blue"), Ok((0, 0, 128)));
    }

    #[test]
    fn parse_color_spec_x11_name_spellings_agree() {
        for spelling in [
            "DarkSlateGray",
            "darkslategray",
            "dark slate gray",
            "DARK SLATE GRAY",
        ] {
            assert_eq!(parse_color_spec(spelling), Ok((47, 79, 79)), "{spelling}");
        }
    }

    #[test]
    fn parse_color_spec_x11_name_spaces_are_significant() {
        assert_eq!(
            parse_color_spec("dark  slate gray"),
            Err(ColorSpecError::UnknownName)
        );
        assert_eq!(
            parse_color_spec("dark-slate-gray"),
            Err(ColorSpecError::UnknownName)
        );
    }

    #[test]
    fn parse_color_spec_x11_name_non_ascii_is_unknown_name() {
        assert_eq!(
            parse_color_spec("gr\u{e9}en"),
            Err(ColorSpecError::UnknownName)
        );
        assert_eq!(
            parse_color_spec("\u{4e2d}\u{6587}"),
            Err(ColorSpecError::UnknownName)
        );
    }

    #[test]
    fn parse_color_spec_x11_name_trims_whitespace() {
        assert_eq!(parse_color_spec("  green\t"), Ok((0, 255, 0)));
        assert_eq!(parse_color_spec("\n dark slate gray \r"), Ok((47, 79, 79)));
    }

    #[test]
    fn parse_color_spec_rgbi_values() {
        assert_eq!(parse_color_spec("rgbi:1/0/0"), Ok((0xff, 0, 0)));
        assert_eq!(parse_color_spec("rgbi:0.5/0.5/0.5"), Ok((0x80, 0x80, 0x80)));
        assert_eq!(parse_color_spec("rgbi:0/0/0"), Ok((0, 0, 0)));
        assert_eq!(parse_color_spec("rgbi:+0.5/1e-1/0"), Ok((0x80, 0x1a, 0)));
    }

    #[test]
    fn parse_color_spec_rgbi_clamps() {
        assert_eq!(parse_color_spec("rgbi:2/-1/0"), Ok((0xff, 0, 0)));
        // An exponent too large for f64 is still a number in the grammar.
        assert_eq!(parse_color_spec("rgbi:1e999/-1e999/0"), Ok((0xff, 0, 0)));
    }

    #[test]
    fn parse_color_spec_rgbi_accepts_the_float_grammar() {
        for (text, value) in [
            ("1", 0xff),
            ("+1", 0xff),
            ("0.", 0),
            (".5", 0x80),
            ("1.", 0xff),
            ("+.5", 0x80),
            ("5E-1", 0x80),
            ("0.5e0", 0x80),
            ("0.5e+0", 0x80),
            ("-0", 0),
        ] {
            assert_eq!(
                parse_color_spec(&format!("rgbi:{text}/0/0")),
                Ok((value, 0, 0)),
                "{text}"
            );
        }
    }

    #[test]
    fn parse_color_spec_rgbi_rejects_what_is_not_the_float_grammar() {
        for text in [
            "inf", "-inf", "+inf", "Inf", "infinity", "nan", "NaN", "-nan", "0x1p-1", "0x.8", "",
            ".", "+", "-", "e1", ".e1", "1e", "1e+", "1e-", "1.2.3", "1,5", "1 ", " 1", "--1",
            "+-1", "1e1.5", "1_0",
        ] {
            assert_eq!(
                parse_color_spec(&format!("rgbi:{text}/0/0")),
                Err(ColorSpecError::InvalidIntensity),
                "{text:?}"
            );
        }
    }

    #[test]
    fn parse_color_spec_rgbi_errors() {
        assert_eq!(
            parse_color_spec("rgbi:nan/0/0"),
            Err(ColorSpecError::InvalidIntensity)
        );
        assert_eq!(
            parse_color_spec("rgbi:abc/0/0"),
            Err(ColorSpecError::InvalidIntensity)
        );
        assert_eq!(
            parse_color_spec("rgbi://0/0"),
            Err(ColorSpecError::WrongChannelCount { found: 4 })
        );
        assert_eq!(
            parse_color_spec("rgbi:1/2"),
            Err(ColorSpecError::WrongChannelCount { found: 2 })
        );
        assert_eq!(
            parse_color_spec("rgbi:1/2/3/4"),
            Err(ColorSpecError::WrongChannelCount { found: 4 })
        );
        assert_eq!(
            parse_color_spec("rgbi:0/\u{e9}/0"),
            Err(ColorSpecError::InvalidIntensity)
        );
    }

    #[test]
    fn parse_color_spec_rgb_channel_errors() {
        assert_eq!(
            parse_color_spec("rgb:12345/0/0"),
            Err(ColorSpecError::InvalidChannelLength { len: 5 })
        );
        assert_eq!(
            parse_color_spec("rgb:/0/0"),
            Err(ColorSpecError::InvalidChannelLength { len: 0 })
        );
        assert_eq!(
            parse_color_spec("rgb:0//0"),
            Err(ColorSpecError::InvalidChannelLength { len: 0 })
        );
        // The second ':' is part of the first channel, leaving two channels.
        assert_eq!(
            parse_color_spec("rgb::0/0"),
            Err(ColorSpecError::WrongChannelCount { found: 2 })
        );
        assert_eq!(
            parse_color_spec("rgb:ff/00"),
            Err(ColorSpecError::WrongChannelCount { found: 2 })
        );
        assert_eq!(
            parse_color_spec("rgb:ff/00/80/aa"),
            Err(ColorSpecError::WrongChannelCount { found: 4 })
        );
        assert_eq!(
            parse_color_spec("rgb:"),
            Err(ColorSpecError::WrongChannelCount { found: 1 })
        );
        assert_eq!(
            parse_color_spec("rgb:zz/00/00"),
            Err(ColorSpecError::InvalidHexDigit)
        );
    }

    #[test]
    fn parse_color_spec_non_ascii_hash_three_bytes_is_err() {
        // "aé" is 3 bytes; slicing [0..1], [1..2] would cut inside 'é'.
        let spec = "#a\u{e9}";
        assert_eq!(spec.len() - 1, 3);
        assert_eq!(parse_color_spec(spec), Err(ColorSpecError::InvalidHexDigit));
    }

    #[test]
    fn parse_color_spec_non_ascii_hash_six_bytes_is_err() {
        // The OSC 11 panic case: "aéaé" is 6 bytes.
        let spec = "#a\u{e9}a\u{e9}";
        assert_eq!(spec.len() - 1, 6);
        assert_eq!(parse_color_spec(spec), Err(ColorSpecError::InvalidHexDigit));
    }

    #[test]
    fn parse_color_spec_non_ascii_hash_twelve_bytes_is_err() {
        let spec = "#a\u{e9}a\u{e9}a\u{e9}a\u{e9}a\u{e9}a\u{e9}";
        assert_eq!(spec.len() - 1, 18);
        assert!(parse_color_spec(spec).is_err());
        // Exactly 12 bytes: 6 x 2-byte characters.
        let spec = "#\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}";
        assert_eq!(spec.len() - 1, 12);
        assert!(parse_color_spec(spec).is_err());
    }

    #[test]
    fn parse_color_spec_non_ascii_rgb_channel_is_err() {
        assert!(parse_color_spec("rgb:\u{e9}/00/00").is_err());
        assert!(parse_color_spec("rgb:ff/a\u{e9}/00").is_err());
        assert!(parse_color_spec("rgb:ff/00/\u{e9}\u{e9}").is_err());
    }

    #[test]
    fn parse_color_spec_non_ascii_prefix_boundary_is_err() {
        // The prefix comparison slices at byte 4/5; a multi-byte character
        // straddling that offset must not panic.
        assert!(parse_color_spec("rg\u{e9}:00/00/00").is_err());
        assert!(parse_color_spec("rgb\u{e9}00/00/00").is_err());
        assert!(parse_color_spec("\u{e9}\u{e9}\u{e9}").is_err());
    }

    #[test]
    fn parse_color_spec_rejects_signs_and_non_hex() {
        assert_eq!(
            parse_color_spec("#+a+a+a"),
            Err(ColorSpecError::InvalidHexDigit)
        );
        assert_eq!(
            parse_color_spec("#gggggg"),
            Err(ColorSpecError::InvalidHexDigit)
        );
        assert_eq!(
            parse_color_spec("rgb:+f/00/00"),
            Err(ColorSpecError::InvalidHexDigit)
        );
    }

    #[test]
    fn color_spec_error_messages_describe_the_failure() {
        assert_eq!(
            ColorSpecError::InvalidHexLength { len: 4 }.to_string(),
            "'#' colour specification has 4 hex digits; expected 3, 6, 9 or 12"
        );
        assert_eq!(
            ColorSpecError::WrongChannelCount { found: 2 }.to_string(),
            "colour specification has 2 channels; expected 3"
        );
    }

    proptest! {
        #[test]
        fn parse_color_spec_never_panics_on_arbitrary_string(s in any::<String>()) {
            let _ = parse_color_spec(&s);
        }

        #[test]
        fn parse_color_spec_never_panics_on_hash_prefixed(s in "#\\PC{0,12}") {
            let _ = parse_color_spec(&s);
        }

        #[test]
        fn parse_color_spec_never_panics_on_rgb_prefixed(
            s in "rgb:\\PC{0,6}/\\PC{0,6}/\\PC{0,6}"
        ) {
            let _ = parse_color_spec(&s);
        }

        #[test]
        fn parse_color_spec_never_panics_on_rgbi_prefixed(
            s in "rgbi:\\PC{0,8}/\\PC{0,8}/\\PC{0,8}"
        ) {
            let _ = parse_color_spec(&s);
        }

        #[test]
        fn parse_color_spec_never_panics_on_rgbi_prefixed_free_form(s in "rgbi:\\PC{0,24}") {
            let _ = parse_color_spec(&s);
        }

        #[test]
        fn parse_color_spec_rgbi_finite_floats_always_ok(
            r in -10.0f64..10.0, g in -10.0f64..10.0, b in -10.0f64..10.0
        ) {
            let spec = format!("rgbi:{r}/{g}/{b}");
            prop_assert!(parse_color_spec(&spec).is_ok());
        }
    }

    #[test]
    fn scale_hex_channel_five_digit_returns_none() {
        // Length 5 is not in 1–4 → the `_ => return None` arm
        assert_eq!(scale_hex_channel("fffff"), None);
    }

    #[test]
    fn scale_hex_channel_rejects_signs() {
        assert_eq!(scale_hex_channel("+f"), None);
        assert_eq!(scale_hex_channel("-1"), None);
        assert_eq!(scale_hex_channel("+"), None);
    }

    #[test]
    fn scale_hex_channel_empty_returns_none() {
        // Empty string: from_str_radix will fail → None via `?`
        assert_eq!(scale_hex_channel(""), None);
    }

    #[test]
    fn scale_hex_channel_one_digit() {
        // 'a' → 0xaa = 170
        assert_eq!(scale_hex_channel("a"), Some(0xaa));
    }

    #[test]
    fn scale_hex_channel_two_digits() {
        assert_eq!(scale_hex_channel("ff"), Some(0xff));
        assert_eq!(scale_hex_channel("80"), Some(0x80));
    }

    #[test]
    fn scale_hex_channel_three_digits() {
        // 0xABC >> 4 = 0xAB = 171
        assert_eq!(scale_hex_channel("ABC"), Some(0xAB));
    }

    #[test]
    fn scale_hex_channel_four_digits() {
        // 0xABCD >> 8 = 0xAB = 171
        assert_eq!(scale_hex_channel("ABCD"), Some(0xAB));
    }
}
