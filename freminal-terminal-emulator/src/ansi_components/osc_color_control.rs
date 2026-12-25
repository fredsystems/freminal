// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Parsing of kitty's colour-control sequence, `OSC 21`.
//!
//! See <https://sw.kovidgoyal.net/kitty/color-stack/>, "Setting and querying
//! colors". The body is `21 ; field ; field ...` where each field is
//! `key`, `key=` or `key=value`:
//!
//! - `key` resets the colour to its startup value;
//! - `key=?` queries it;
//! - `key=` makes it the dynamic colour (not allowed for palette entries);
//! - `key=colour` sets it; a trailing `@alpha` is accepted and discarded,
//!   except on the transparent background keys, which keep it.
//!
//! A key is a colour name (`foreground`, `background`, `cursor`, ...), a
//! decimal palette index, or `transparent_background_color1` to `7` (the digit
//! may have leading zeros, as a palette index may). Any other
//! key is kept as
//! [`ColorControlItem::Unknown`] so the reply can report it.
//!
//! The body is split on `;` as **bytes**, like the other colour parsers: a
//! colour name may contain spaces and a key may be any bytes. The number of
//! fields examined is capped; the rest are ignored.
//!
//! Logging is payload-free: skipped fields are reported by a count in one
//! `warn!` per sequence, and a `debug!` names the error classes (never the
//! bytes) and the sequence length.

use freminal_common::buffer_states::osc::AnsiOscType;
use freminal_common::buffer_states::osc_color_control::{
    ColorControlItem, ColorControlKey, ColorControlOp, PaletteKey, TransparentKey,
};
use freminal_common::buffer_states::osc_terminator::OscTerminator;
use freminal_common::buffer_states::terminal_output::TerminalOutput;
use freminal_common::colors::{
    ColorSpecError, DynamicColorSlot, TransparentBackgroundColor, TransparentColorIndex,
    parse_color_spec_ignoring_alpha, parse_color_spec_with_alpha,
};

use super::osc_skipped::Skipped;

/// The most fields of one sequence that are examined. The palette has 256
/// entries and there are a handful of named colours, so 512 fields is room
/// for a full palette set with every name besides; a longer sequence is not
/// legitimate and the rest of it is ignored.
const MAX_COLOR_CONTROL_FIELDS: usize = 512;

/// The most significant digits of a palette key: `255` has three.
const MAX_PALETTE_KEY_DIGITS: usize = 3;

/// Why one field of the sequence was skipped.
///
/// The [`Display`](std::fmt::Display) text names the class of the error only
/// and never contains a byte of the field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SkipReason {
    /// The value was not valid UTF-8.
    NotUtf8,
    /// The value failed to parse as a colour spec.
    Spec(ColorSpecError),
    /// A palette entry was asked to become the dynamic colour, which the
    /// protocol does not allow.
    DynamicPaletteEntry,
}

impl std::fmt::Display for SkipReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotUtf8 => f.write_str("value is not valid UTF-8"),
            Self::Spec(error) => write!(f, "{error}"),
            Self::DynamicPaletteEntry => {
                f.write_str("palette entry cannot be set to the dynamic colour")
            }
        }
    }
}

/// The `;`-separated fields of an OSC body after the OSC number.
fn fields_after_number(raw_params: &[u8]) -> impl Iterator<Item = &[u8]> {
    raw_params.split(|b| *b == b';').skip(1)
}

/// Read a palette key: a non-empty run of ASCII digits with leading zeros
/// kept only as a count (the reply echoes the key as written), at most
/// [`MAX_PALETTE_KEY_DIGITS`] significant digits and a value of 0..=255.
fn parse_palette_key(key: &[u8]) -> Option<PaletteKey> {
    if key.is_empty() || !key.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let first_significant = key.iter().position(|b| *b != b'0');
    let Some(start) = first_significant else {
        // Every digit is zero: the last one is the digit, the rest are padding.
        return Some(PaletteKey {
            index: 0,
            leading_zeros: key.len() - 1,
        });
    };
    let significant = key.get(start..)?;
    if significant.len() > MAX_PALETTE_KEY_DIGITS {
        return None;
    }
    let index = std::str::from_utf8(significant).ok()?.parse::<u8>().ok()?;
    Some(PaletteKey {
        index,
        leading_zeros: start,
    })
}

/// Read a transparent background key: the key name and a non-empty run of
/// ASCII digits whose value, once leading zeros are stripped, is 1 to 7.
///
/// The zeros are kept only as a count, since the reply echoes the key as
/// written; a run of digits of any length is judged without being converted to
/// a number.
fn parse_transparent_key(key: &[u8]) -> Option<TransparentKey> {
    let suffix = key.strip_prefix(TransparentKey::PREFIX.as_bytes())?;
    if !suffix.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let leading_zeros = suffix.iter().position(|b| *b != b'0')?;
    match suffix.get(leading_zeros..)? {
        [digit @ b'1'..=b'7'] => Some(TransparentKey {
            index: TransparentColorIndex::new(digit.saturating_sub(b'0'))?,
            leading_zeros,
        }),
        _ => None,
    }
}

/// Read a key: a colour name freminal supports, a palette index or a
/// transparent background slot. `None` for any other key.
fn parse_key(key: &[u8]) -> Option<ColorControlKey> {
    let slot = match key {
        b"foreground" => DynamicColorSlot::Foreground,
        b"background" => DynamicColorSlot::Background,
        b"selection_background" => DynamicColorSlot::SelectionBackground,
        b"selection_foreground" => DynamicColorSlot::SelectionForeground,
        b"cursor" => DynamicColorSlot::Cursor,
        b"cursor_text" => DynamicColorSlot::CursorText,
        b"visual_bell" => DynamicColorSlot::VisualBell,
        _ => {
            return parse_palette_key(key)
                .map(ColorControlKey::Palette)
                .or_else(|| {
                    parse_transparent_key(key).map(ColorControlKey::TransparentBackground)
                });
        }
    };
    Some(ColorControlKey::Slot(slot))
}

/// Read what a field asks of a known key. `value` is `None` when the field
/// had no `=`.
fn parse_op(key: ColorControlKey, value: Option<&[u8]>) -> Result<ColorControlOp, SkipReason> {
    let op = match value {
        None => ColorControlOp::Reset,
        Some(b"?") => ColorControlOp::Query,
        Some(b"") => ColorControlOp::Dynamic,
        Some(value) => {
            let spec = std::str::from_utf8(value).map_err(|_| SkipReason::NotUtf8)?;
            if matches!(key, ColorControlKey::TransparentBackground(_)) {
                let (rgb, opacity) = parse_color_spec_with_alpha(spec).map_err(SkipReason::Spec)?;
                ColorControlOp::SetTransparent(TransparentBackgroundColor { rgb, opacity })
            } else {
                ColorControlOp::Set(
                    parse_color_spec_ignoring_alpha(spec).map_err(SkipReason::Spec)?,
                )
            }
        }
    };
    if matches!(
        (key, op),
        (ColorControlKey::Palette(_), ColorControlOp::Dynamic)
    ) {
        return Err(SkipReason::DynamicPaletteEntry);
    }
    Ok(op)
}

/// Read one field. `Ok(None)` means the field is empty-keyed and skipped
/// silently.
fn parse_field(field: &[u8]) -> Result<Option<ColorControlItem>, SkipReason> {
    let (key, value) = field
        .iter()
        .position(|b| *b == b'=')
        .map_or((field, None), |at| {
            (field.get(..at).unwrap_or_default(), field.get(at + 1..))
        });
    if key.is_empty() {
        return Ok(None);
    }
    let Some(known) = parse_key(key) else {
        return Ok(Some(ColorControlItem::Unknown(Box::from(key))));
    };
    parse_op(known, value).map(|op| Some(ColorControlItem::Known { key: known, op }))
}

/// Handle OSC 21 (kitty colour control).
///
/// Fields are read in wire order; at most [`MAX_COLOR_CONTROL_FIELDS`] are
/// examined. Nothing is emitted when no field yields an item.
///
/// `terminator` is how the sequence ended; a query's reply ends with it.
pub(super) fn handle_osc_color_control(
    raw_params: &[u8],
    terminator: OscTerminator,
    output: &mut Vec<TerminalOutput>,
) {
    let mut items = Vec::new();
    let mut skipped = Skipped::default();

    let mut fields = fields_after_number(raw_params);
    for field in fields.by_ref().take(MAX_COLOR_CONTROL_FIELDS) {
        match parse_field(field) {
            Ok(Some(item)) => items.push(item),
            Ok(None) => {}
            Err(reason) => skipped.record(reason),
        }
    }
    let ignored = fields.count();
    if ignored > 0 {
        tracing::debug!(
            "OSC 21: {ignored} field(s) past the {MAX_COLOR_CONTROL_FIELDS}-field limit ignored"
        );
    }
    skipped.log("OSC 21", "field(s)", raw_params);

    if !items.is_empty() {
        output.push(TerminalOutput::OscResponse(AnsiOscType::ColorControl(
            items, terminator,
        )));
    }
}

#[cfg(test)]
mod tests {
    use super::super::osc::AnsiOscParser;
    use super::MAX_COLOR_CONTROL_FIELDS;
    use freminal_common::buffer_states::osc::AnsiOscType;
    use freminal_common::buffer_states::osc_color_control::{
        ColorControlItem, ColorControlKey, ColorControlOp, PaletteKey, TransparentKey,
    };
    use freminal_common::buffer_states::osc_terminator::OscTerminator;
    use freminal_common::buffer_states::terminal_output::TerminalOutput;
    use freminal_common::colors::{
        DynamicColorSlot, TransparentBackgroundColor, TransparentColorIndex, TransparentOpacity,
        UnitOpacity,
    };

    fn feed_osc(payload: &[u8]) -> Vec<TerminalOutput> {
        let mut parser = AnsiOscParser::new();
        let mut output = Vec::new();
        for &b in payload {
            parser.ansiparser_inner_osc(b, &mut output);
        }
        output
    }

    fn items(items: Vec<ColorControlItem>) -> Vec<TerminalOutput> {
        vec![TerminalOutput::OscResponse(AnsiOscType::ColorControl(
            items,
            OscTerminator::Bel,
        ))]
    }

    fn known(key: ColorControlKey, op: ColorControlOp) -> ColorControlItem {
        ColorControlItem::Known { key, op }
    }

    fn slot(slot: DynamicColorSlot, op: ColorControlOp) -> ColorControlItem {
        known(ColorControlKey::Slot(slot), op)
    }

    fn palette(index: u8, op: ColorControlOp) -> ColorControlItem {
        known(ColorControlKey::Palette(PaletteKey::plain(index)), op)
    }

    /// A palette key written with `leading_zeros` zeros before its digits.
    fn padded(index: u8, leading_zeros: usize, op: ColorControlOp) -> ColorControlItem {
        known(
            ColorControlKey::Palette(PaletteKey {
                index,
                leading_zeros,
            }),
            op,
        )
    }

    fn unknown(key: &[u8]) -> ColorControlItem {
        ColorControlItem::Unknown(Box::from(key))
    }

    use ColorControlOp::{Dynamic, Query, Reset, Set};
    use DynamicColorSlot::{
        Background, Cursor, CursorText, Foreground, SelectionBackground, SelectionForeground,
        VisualBell,
    };

    const NAMED: [(&str, DynamicColorSlot); 7] = [
        ("foreground", Foreground),
        ("background", Background),
        ("selection_background", SelectionBackground),
        ("selection_foreground", SelectionForeground),
        ("cursor", Cursor),
        ("cursor_text", CursorText),
        ("visual_bell", VisualBell),
    ];

    #[test]
    fn every_named_key_with_every_op() {
        for (name, which) in NAMED {
            assert_eq!(
                feed_osc(format!("21;{name}=?\x07").as_bytes()),
                items(vec![slot(which, Query)]),
                "{name} query"
            );
            assert_eq!(
                feed_osc(format!("21;{name}=#102030\x07").as_bytes()),
                items(vec![slot(which, Set((0x10, 0x20, 0x30)))]),
                "{name} set"
            );
            assert_eq!(
                feed_osc(format!("21;{name}=\x07").as_bytes()),
                items(vec![slot(which, Dynamic)]),
                "{name} dynamic"
            );
            assert_eq!(
                feed_osc(format!("21;{name}\x07").as_bytes()),
                items(vec![slot(which, Reset)]),
                "{name} reset"
            );
        }
    }

    #[test]
    fn keys_are_matched_exactly() {
        assert_eq!(
            feed_osc(b"21;Foreground=?;foreground =?; foreground=?\x07"),
            items(vec![
                unknown(b"Foreground"),
                unknown(b"foreground "),
                unknown(b" foreground"),
            ])
        );
    }

    #[test]
    fn palette_keys() {
        assert_eq!(
            feed_osc(b"21;0=?;255=?;007=?;000=?;00255=?;00=?;7=?\x07"),
            items(vec![
                palette(0, Query),
                palette(255, Query),
                padded(7, 2, Query),
                padded(0, 2, Query),
                padded(255, 2, Query),
                padded(0, 1, Query),
                palette(7, Query),
            ])
        );
    }

    #[test]
    fn a_palette_key_keeps_its_leading_zero_count() {
        let key = |text: &[u8]| {
            feed_osc(&[b"21;", text, b"=?\x07"].concat())
                .into_iter()
                .find_map(|output| match output {
                    TerminalOutput::OscResponse(AnsiOscType::ColorControl(items, _)) => {
                        items.into_iter().next()
                    }
                    _ => None,
                })
        };
        assert_eq!(key(b"0"), Some(palette(0, Query)));
        assert_eq!(key(b"00"), Some(padded(0, 1, Query)));
        assert_eq!(key(b"000"), Some(padded(0, 2, Query)));
        assert_eq!(key(b"0010"), Some(padded(10, 2, Query)));
        let many = [b"0".repeat(5000), b"9".to_vec()].concat();
        assert_eq!(key(&many), Some(padded(9, 5000, Query)));
    }

    #[test]
    fn palette_keys_out_of_range_are_unknown() {
        assert_eq!(
            feed_osc(b"21;256=?;1234=?;0256=?;999=\x07"),
            items(vec![
                unknown(b"256"),
                unknown(b"1234"),
                unknown(b"0256"),
                unknown(b"999"),
            ])
        );
    }

    #[test]
    fn palette_key_with_every_op_but_dynamic() {
        assert_eq!(
            feed_osc(b"21;4=red;5=?;6\x07"),
            items(vec![
                palette(4, Set((255, 0, 0))),
                palette(5, Query),
                palette(6, Reset),
            ])
        );
    }

    #[test]
    fn palette_key_set_to_dynamic_is_skipped() {
        assert_eq!(feed_osc(b"21;5=\x07"), []);
        assert_eq!(
            feed_osc(b"21;5=;foreground=?\x07"),
            items(vec![slot(Foreground, Query)])
        );
    }

    #[test]
    fn non_digit_palette_lookalikes_are_unknown() {
        assert_eq!(
            feed_osc(b"21;+1=?;-1=?;1a=?;0x1=?\x07"),
            items(vec![
                unknown(b"+1"),
                unknown(b"-1"),
                unknown(b"1a"),
                unknown(b"0x1"),
            ])
        );
    }

    fn transparent(n: u8, op: ColorControlOp) -> ColorControlItem {
        let index = TransparentColorIndex::new(n).expect("index in 1..=7");
        known(
            ColorControlKey::TransparentBackground(TransparentKey::plain(index)),
            op,
        )
    }

    /// A transparent key written with `leading_zeros` zeros before its digit.
    fn transparent_padded(n: u8, leading_zeros: usize, op: ColorControlOp) -> ColorControlItem {
        let index = TransparentColorIndex::new(n).expect("index in 1..=7");
        known(
            ColorControlKey::TransparentBackground(TransparentKey {
                index,
                leading_zeros,
            }),
            op,
        )
    }

    #[test]
    fn a_transparent_background_key_keeps_its_leading_zero_count() {
        assert_eq!(
            feed_osc(
                b"21;transparent_background_color01=?;transparent_background_color007=?;transparent_background_color0000003=?\x07"
            ),
            items(vec![
                transparent_padded(1, 1, Query),
                transparent_padded(7, 2, Query),
                transparent_padded(3, 6, Query),
            ])
        );
        let many = [
            b"21;transparent_background_color".to_vec(),
            b"0".repeat(5000),
            b"4=?\x07".to_vec(),
        ]
        .concat();
        assert_eq!(
            feed_osc(&many),
            items(vec![transparent_padded(4, 5000, Query)])
        );
    }

    fn fixed(value: f32) -> TransparentOpacity {
        TransparentOpacity::Fixed(UnitOpacity::new(value).expect("opacity in 0.0..=1.0"))
    }

    fn set_transparent(rgb: (u8, u8, u8), opacity: TransparentOpacity) -> ColorControlOp {
        ColorControlOp::SetTransparent(TransparentBackgroundColor { rgb, opacity })
    }

    #[test]
    fn transparent_background_keys_take_every_op() {
        for n in [1u8, 7] {
            assert_eq!(
                feed_osc(format!("21;transparent_background_color{n}=red@0.5\x07").as_bytes()),
                items(vec![transparent(
                    n,
                    set_transparent((255, 0, 0), fixed(0.5))
                )]),
                "{n} set with alpha"
            );
            assert_eq!(
                feed_osc(format!("21;transparent_background_color{n}=#00ff00\x07").as_bytes()),
                items(vec![transparent(
                    n,
                    set_transparent((0, 255, 0), TransparentOpacity::Window)
                )]),
                "{n} set without alpha"
            );
            assert_eq!(
                feed_osc(format!("21;transparent_background_color{n}=?\x07").as_bytes()),
                items(vec![transparent(n, Query)]),
                "{n} query"
            );
            assert_eq!(
                feed_osc(format!("21;transparent_background_color{n}=\x07").as_bytes()),
                items(vec![transparent(n, Dynamic)]),
                "{n} dynamic"
            );
            assert_eq!(
                feed_osc(format!("21;transparent_background_color{n}\x07").as_bytes()),
                items(vec![transparent(n, Reset)]),
                "{n} reset"
            );
        }
    }

    #[test]
    fn out_of_range_transparent_background_keys_are_unknown() {
        for key in [
            "transparent_background_color0",
            "transparent_background_color8",
            "transparent_background_color10",
            "transparent_background_color00",
            "transparent_background_color000",
            "transparent_background_color08",
            "transparent_background_color010",
            "transparent_background_color",
            "transparent_background_color1x",
            "transparent_background_color+1",
        ] {
            assert_eq!(
                feed_osc(format!("21;{key}=red\x07").as_bytes()),
                items(vec![unknown(key.as_bytes())]),
                "{key}"
            );
        }
    }

    #[test]
    fn an_invalid_transparent_colour_skips_only_that_field() {
        assert_eq!(
            feed_osc(
                b"21;foreground=red;transparent_background_color2=nonsense@0.5;transparent_background_color3=blue@0.25;background=?\x07"
            ),
            items(vec![
                slot(Foreground, Set((255, 0, 0))),
                transparent(
                    3,
                    set_transparent((0, 0, 255), fixed(0.25))
                ),
                slot(Background, Query),
            ])
        );
        assert_eq!(feed_osc(b"21;transparent_background_color2=\xff\x07"), []);
    }

    #[test]
    fn alpha_is_kept_on_transparent_keys_and_discarded_elsewhere() {
        assert_eq!(
            feed_osc(b"21;foreground=red@0.5;transparent_background_color1=red@0.5\x07"),
            items(vec![
                slot(Foreground, Set((255, 0, 0))),
                transparent(1, set_transparent((255, 0, 0), fixed(0.5))),
            ])
        );
    }

    #[test]
    fn unknown_key_keeps_its_bytes_whatever_follows() {
        for tail in [
            &b""[..],
            b"=",
            b"=?",
            b"=red",
            b"=\xff\xfe",
            b"=not a colour",
        ] {
            let mut payload = b"21;weird \xff\x80key".to_vec();
            payload.extend_from_slice(tail);
            payload.push(0x07);
            assert_eq!(
                feed_osc(&payload),
                items(vec![unknown(b"weird \xff\x80key")]),
                "{tail:?}"
            );
        }
    }

    #[test]
    fn empty_key_fields_are_skipped_silently() {
        assert_eq!(
            feed_osc(b"21;;foreground=?\x07"),
            items(vec![slot(Foreground, Query)])
        );
        assert_eq!(
            feed_osc(b"21;foreground=?;\x07"),
            items(vec![slot(Foreground, Query)])
        );
        assert_eq!(feed_osc(b"21;;;\x07"), []);
        assert_eq!(feed_osc(b"21;=red;=?\x07"), []);
    }

    #[test]
    fn wire_order_is_kept() {
        assert_eq!(
            feed_osc(b"21;foreground=white;foreground=?\x07"),
            items(vec![
                slot(Foreground, Set((255, 255, 255))),
                slot(Foreground, Query),
            ])
        );
    }

    #[test]
    fn an_invalid_colour_skips_only_that_field() {
        assert_eq!(
            feed_osc(b"21;foreground=notacolor;background=blue;cursor=\xff\x07"),
            items(vec![slot(Background, Set((0, 0, 255)))])
        );
        assert_eq!(feed_osc(b"21;foreground=notacolor\x07"), []);
    }

    #[test]
    fn colour_name_with_spaces_and_wide_gamut_values_parse() {
        assert_eq!(
            feed_osc(b"21;background=dark slate gray;cursor=oklch(0.5 0.1 180)\x07"),
            items(vec![
                slot(Background, Set((47, 79, 79))),
                slot(Cursor, Set((0, 117, 101))),
            ])
        );
    }

    #[test]
    fn the_alpha_suffix_is_discarded() {
        assert_eq!(
            feed_osc(b"21;foreground=red@0.5;5=#00ff00@0.2\x07"),
            items(vec![
                slot(Foreground, Set((255, 0, 0))),
                palette(5, Set((0, 255, 0))),
            ])
        );
        assert_eq!(feed_osc(b"21;foreground=@0.5\x07"), []);
    }

    #[test]
    fn a_value_keeps_everything_after_the_first_equals() {
        // `=` in a value is part of the value, which then fails to parse.
        assert_eq!(feed_osc(b"21;foreground=a=b\x07"), []);
    }

    #[test]
    fn a_body_with_no_fields_emits_nothing() {
        assert_eq!(feed_osc(b"21\x07"), []);
        assert_eq!(feed_osc(b"21;\x07"), []);
    }

    #[test]
    fn exactly_the_field_limit_is_parsed() {
        let mut payload = b"21".to_vec();
        for _ in 0..MAX_COLOR_CONTROL_FIELDS {
            payload.extend_from_slice(b";1=?");
        }
        payload.push(0x07);
        let expected = vec![palette(1, Query); MAX_COLOR_CONTROL_FIELDS];
        assert_eq!(feed_osc(&payload), items(expected));
    }

    #[test]
    fn fields_past_the_limit_are_ignored() {
        let mut payload = b"21".to_vec();
        for _ in 0..MAX_COLOR_CONTROL_FIELDS {
            payload.extend_from_slice(b";1=?");
        }
        payload.extend_from_slice(b";2=?;3=?\x07");
        let expected = vec![palette(1, Query); MAX_COLOR_CONTROL_FIELDS];
        assert_eq!(feed_osc(&payload), items(expected));
    }

    #[test]
    fn empty_fields_count_toward_the_limit() {
        let mut payload = b"21".to_vec();
        payload.extend(std::iter::repeat_n(b';', MAX_COLOR_CONTROL_FIELDS));
        payload.extend_from_slice(b";1=?\x07");
        assert_eq!(feed_osc(&payload), []);
    }

    #[test]
    fn the_ignored_field_count_is_logged_without_payload() {
        const SECRET: &str = "s3cr3t-payload";
        let mut payload = b"21".to_vec();
        for _ in 0..MAX_COLOR_CONTROL_FIELDS {
            payload.extend_from_slice(b";1=?");
        }
        payload.extend_from_slice(format!(";{SECRET}=?;{SECRET}=?\x07").as_bytes());
        let events = crate::log_capture::capture(|| {
            let _ = feed_osc(&payload);
        });
        assert!(
            events
                .iter()
                .any(|(level, text)| *level == tracing::Level::DEBUG && text.contains("2 field")),
            "{events:?}"
        );
        assert!(events.iter().all(|(_, text)| !text.contains(SECRET)));
    }

    #[test]
    fn skipped_fields_warn_once_without_payload() {
        const SECRET: &str = "s3cr3t-payload";
        let mut bytes =
            format!("21;foreground={SECRET};background={SECRET};5=;cursor=").into_bytes();
        bytes.extend_from_slice(b"\xff\xfe\x07");
        let events = crate::log_capture::capture(|| {
            let _ = feed_osc(&bytes);
        });
        let warns = crate::log_capture::warnings(&events);
        assert_eq!(warns.len(), 1, "{events:?}");
        for (level, text) in &events {
            assert!(!text.contains(SECRET), "{level} log leaks: {text}");
        }
        assert!(
            events.iter().any(|(level, text)| {
                *level == tracing::Level::DEBUG
                    && text.contains("dynamic colour")
                    && text.contains("not valid UTF-8")
            }),
            "{events:?}"
        );
    }

    #[test]
    fn push_and_pop_colors() {
        for body in [&b"30001\x07"[..], b"30001;ignored;body\x07", b"30001;\x07"] {
            assert_eq!(
                feed_osc(body),
                vec![TerminalOutput::OscResponse(AnsiOscType::PushColors)],
                "{body:?}"
            );
        }
        for body in [&b"30101\x07"[..], b"30101;ignored;body\x07", b"30101;\x07"] {
            assert_eq!(
                feed_osc(body),
                vec![TerminalOutput::OscResponse(AnsiOscType::PopColors)],
                "{body:?}"
            );
        }
    }

    #[test]
    fn the_stack_numbers_have_no_neighbours() {
        for body in [&b"30000\x07"[..], b"30002\x07", b"30100\x07", b"30102\x07"] {
            assert_eq!(feed_osc(body), [], "{body:?}");
        }
    }
}
