//! The colour-control reply oracles of `terminal_state`: what must hold of
//! every kitty colour-control reply and every colour-stack report the emulator
//! writes back.
//!
//! An OSC 21 reply is `OSC 21 ; key=value ; ... ST`, built from colours the
//! emulator formats itself and from unknown key names a program chose. The key
//! names reach the reply only as unpadded base64, so a program cannot put a
//! control byte or a separator into its own reply. [`check_color_control_reply`]
//! is pure: it names the first rule a reply breaks and holds none of the bytes.
//!
//! A colour-stack report is `CSI ? used ; last # Q`. [`check_color_stack_report`]
//! checks it from the reply alone: `used <= last <= COLOR_STACK_DEPTH`.
//! Both oracles read replies only, never emulator state, so they cannot agree
//! with the emulator by construction.

use freminal_common::buffer_states::color_stack::COLOR_STACK_DEPTH;
use freminal_common::colors::{
    BackgroundTransparency, TransparentBackgroundColor, TransparentBackgroundColors,
    TransparentColorIndex, TransparentOpacity,
};
use freminal_terminal_emulator::ansi_components::osc::MAX_OSC_COLOR_CONTROL_BYTES;

use crate::reply_body;

/// The most reply-body bytes an OSC 21 sequence of `MAX_OSC_COLOR_CONTROL_BYTES`
/// bytes can draw, and the bound [`check_color_control_reply`] holds replies to.
///
/// Every field of a sequence costs at least two input bytes (a key byte and
/// its `;` separator) and adds at most eleven reply bytes (the `;` separator
/// and the field text). The worst field is a one-byte unknown key: `x` is
/// answered `unknown=eA`, ten bytes and a separator. Longer unknown keys expand
/// 4/3 under base64 plus the eight-byte `unknown=` label, so they cost less per
/// input byte (two-byte keys 12 per 3, three-byte 13 per 4). A palette query
/// `0=?` is four input bytes and fifteen reply bytes (`0=rgb:xx/xx/xx;`), and
/// a named slot costs more input per field than that. The reply is `21;` then
/// `n` fields and `n - 1` separators for an input of `2 + 2n` bytes at most
/// `MAX_OSC_COLOR_CONTROL_BYTES`, so the body is at most
/// `11 * (MAX_OSC_COLOR_CONTROL_BYTES - 2) / 2 + 2`, which is below
/// `MAX_OSC_COLOR_CONTROL_BYTES / 2 * 11`.
pub const MAX_COLOR_CONTROL_REPLY_BODY: usize = MAX_OSC_COLOR_CONTROL_BYTES / 2 * 11;

/// The seven dynamic-colour key names `OSC 21` replies use.
const SLOT_NAMES: [&str; 7] = [
    "foreground",
    "background",
    "selection_background",
    "selection_foreground",
    "cursor",
    "cursor_text",
    "visual_bell",
];

/// The key of a field that echoes a key the emulator did not recognise.
const UNKNOWN_KEY: &str = "unknown";

/// Window opacities the harness delivers: the usual values, the bounds, and
/// the ones the emulator must clamp or ignore (NaN, infinity, out of range).
const WINDOW_OPACITIES: [f32; 10] = [
    1.0,
    0.0,
    0.5,
    f32::NAN,
    0.8,
    0.25,
    -0.5,
    2.0,
    f32::INFINITY,
    0.123_456,
];

/// Opacities of the configured transparent colours the harness delivers; a
/// negative one follows the window.
const CONFIGURED_OPACITIES: [f64; 6] = [-1.0, 0.0, 0.5, 1.0, 0.3333, 7.0];

/// The background transparency the harness delivers as the host's
/// `BackgroundTransparencyChange` value, from two bytes of the fuzz input.
///
/// `window` picks the window opacity from [`WINDOW_OPACITIES`]. Bit `n - 1`
/// of `configured` sets slot `n` to a configured colour, and `window` also
/// picks its opacity, so a slot may follow the window or be fixed.
#[must_use]
pub fn background_transparency(window: u8, configured: u8) -> BackgroundTransparency {
    let window_opacity = WINDOW_OPACITIES
        .get(usize::from(window) % WINDOW_OPACITIES.len())
        .copied()
        .unwrap_or(1.0);
    let mut colors = TransparentBackgroundColors::empty();
    for number in 1..=7u8 {
        let Some(index) = TransparentColorIndex::new(number) else {
            continue;
        };
        if (configured >> (number - 1)) & 1 == 0 {
            continue;
        }
        let opacity = CONFIGURED_OPACITIES
            .get((usize::from(window) + usize::from(number)) % CONFIGURED_OPACITIES.len())
            .copied()
            .unwrap_or(1.0);
        colors = colors.with(
            index,
            Some(TransparentBackgroundColor {
                rgb: (
                    number.wrapping_mul(37),
                    255 - number.wrapping_mul(29),
                    number,
                ),
                opacity: TransparentOpacity::from_clamped(opacity),
            }),
        );
    }
    BackgroundTransparency {
        window_opacity,
        configured: colors,
    }
}

/// Which rule an OSC 21 reply broke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorControlViolation {
    /// The reply is not one framed OSC sequence.
    Unframed,
    /// A byte outside printable ASCII (`0x20..=0x7e`) in the body.
    NotPrintableAscii {
        /// Offset in the body.
        offset: usize,
    },
    /// A field with no `=`.
    FieldWithoutEquals {
        /// Index of the field after `21`, counting from 0.
        field: usize,
    },
    /// A key that is not a slot name, a palette index or `unknown`.
    BadKey {
        /// Index of the field.
        field: usize,
    },
    /// A value that is not allowed for its key.
    BadValue {
        /// Index of the field.
        field: usize,
    },
    /// The body is longer than any OSC 21 sequence within the cap can draw.
    TooLong {
        /// Length of the body.
        len: usize,
    },
}

/// Whether a reply is an OSC 21 reply, which is the reply the oracle checks.
///
/// The introducer must be OSC (`ESC ]` or the 8-bit `0x9D`): a cursor position
/// report on row 21 is `CSI 21 ; col R`, whose body also starts with `21;`.
#[must_use]
pub fn is_color_control_reply(reply: &[u8]) -> bool {
    let is_osc = reply.starts_with(b"\x1b]") || reply.starts_with(&[0x9d]);
    is_osc && reply_body(reply).is_ok_and(|(_, body)| body.starts_with(b"21;"))
}

/// A palette index key: decimal `0..=255`, no sign. Leading zeros are allowed:
/// the reply echoes the key as the sender wrote it.
fn is_palette_index(key: &str) -> bool {
    if key.is_empty() || !key.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    // Keep the last digit so an all-zero key reads as `0`.
    let significant = key.trim_start_matches('0');
    let significant = if significant.is_empty() {
        "0"
    } else {
        significant
    };
    significant.parse::<u8>().is_ok()
}

/// A colour value: empty, or `rgb:` and three 2-digit lowercase hex groups.
fn is_color_value(value: &str) -> bool {
    if value.is_empty() {
        return true;
    }
    let Some(groups) = value.strip_prefix("rgb:") else {
        return false;
    };
    let mut count = 0usize;
    for group in groups.split('/') {
        count += 1;
        if group.len() != 2
            || !group
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        {
            return false;
        }
    }
    count == 3
}

/// The stem of the seven transparent background colour keys.
const TRANSPARENT_KEY_STEM: &str = "transparent_background_color";

/// A transparent background colour key: the stem and ASCII digits whose value,
/// once leading zeros are stripped, is `1..=7` (`007` is a key, as it is for a
/// palette index). `0`, `00`, `8`, `10`, a non-digit and an empty suffix are
/// not keys, so the emulator answers them as unknown keys.
fn is_transparent_key(key: &str) -> bool {
    key.strip_prefix(TRANSPARENT_KEY_STEM)
        .is_some_and(|digits| {
            digits.bytes().all(|byte| byte.is_ascii_digit())
                && matches!(
                    digits.trim_start_matches('0'),
                    "1" | "2" | "3" | "4" | "5" | "6" | "7"
                )
        })
}

/// A transparent colour opacity: one digit, a point and exactly four decimals,
/// in `0.0000..=1.0000`.
fn is_transparent_opacity(opacity: &str) -> bool {
    let bytes = opacity.as_bytes();
    let [whole, b'.', decimals @ ..] = bytes else {
        return false;
    };
    if decimals.len() != 4 || !decimals.iter().all(u8::is_ascii_digit) {
        return false;
    }
    match whole {
        b'0' => true,
        b'1' => decimals.iter().all(|digit| *digit == b'0'),
        _ => false,
    }
}

/// A transparent colour value: empty (the slot is empty), or `rgb:rr/gg/bb`
/// then `@` and the opacity to four decimals.
fn is_transparent_value(value: &str) -> bool {
    if value.is_empty() {
        return true;
    }
    let Some((colour, opacity)) = value.split_once('@') else {
        return false;
    };
    colour.starts_with("rgb:") && is_color_value(colour) && is_transparent_opacity(opacity)
}

/// An unpadded base64 value: non-empty, `[A-Za-z0-9+/]` only, and not one
/// character past a whole quad (RFC 4648: a length of 1 mod 4 cannot occur).
fn is_unpadded_base64(value: &str) -> bool {
    !value.is_empty()
        && value.len() % 4 != 1
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/'))
}

/// Check one reply whose body starts with `21;`.
///
/// The body is printable ASCII. Every `;`-separated field after `21` is
/// `key=value`: the key is one of the seven slot names or a palette index
/// (colour values), `transparent_background_color1` to `7`, the digit possibly
/// with leading zeros (empty, or a colour and `@` and an opacity with four
/// decimals in `0.0000..=1.0000`), or `unknown` (a non-empty unpadded base64
/// value). Any other transparent key (`0`, `8`, a second significant digit) is
/// not answered under its own name.
///
/// # Errors
///
/// The first rule broken, as a [`ColorControlViolation`].
pub fn check_color_control_reply(reply: &[u8]) -> Result<(), ColorControlViolation> {
    let (_, body) = reply_body(reply).map_err(|_| ColorControlViolation::Unframed)?;
    if body.len() > MAX_COLOR_CONTROL_REPLY_BODY {
        return Err(ColorControlViolation::TooLong { len: body.len() });
    }
    if let Some(offset) = body.iter().position(|byte| !(0x20..=0x7e).contains(byte)) {
        return Err(ColorControlViolation::NotPrintableAscii { offset });
    }
    let text = std::str::from_utf8(body).map_err(|_| ColorControlViolation::Unframed)?;
    let Some(fields) = text.strip_prefix("21;") else {
        return Err(ColorControlViolation::Unframed);
    };
    for (field, text) in fields.split(';').enumerate() {
        let Some((key, value)) = text.split_once('=') else {
            return Err(ColorControlViolation::FieldWithoutEquals { field });
        };
        let value_ok = if key == UNKNOWN_KEY {
            is_unpadded_base64(value)
        } else if is_transparent_key(key) {
            is_transparent_value(value)
        } else if SLOT_NAMES.contains(&key) || is_palette_index(key) {
            is_color_value(value)
        } else {
            return Err(ColorControlViolation::BadKey { field });
        };
        if !value_ok {
            return Err(ColorControlViolation::BadValue { field });
        }
    }
    Ok(())
}

/// Which rule a colour-stack report broke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorStackViolation {
    /// Not `?`, a decimal number, `;`, a decimal number, `#Q`.
    Malformed,
    /// The pointer is above the high-water mark.
    UsedAboveLast {
        /// The pointer.
        used: usize,
        /// The high-water mark.
        last: usize,
    },
    /// The high-water mark is above the stack depth.
    LastAboveCap {
        /// The high-water mark.
        last: usize,
    },
}

/// The `used` and `last` numbers of a colour-stack report, if `reply` is one.
///
/// A report is `CSI ? used ; last # Q` with a 7- or 8-bit introducer. `None`
/// when `reply` is not shaped like one. Whether the numbers are sane is
/// [`check_color_stack_report`]'s job.
#[must_use]
pub fn parse_color_stack_report(reply: &[u8]) -> Option<(usize, usize)> {
    let is_csi = reply.starts_with(b"\x1b[") || reply.starts_with(&[0x9b]);
    if !is_csi {
        return None;
    }
    let (_, body) = reply_body(reply).ok()?;
    let numbers = body.strip_prefix(b"?")?.strip_suffix(b"#Q")?;
    let text = std::str::from_utf8(numbers).ok()?;
    let (used, last) = text.split_once(';')?;
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(used) || !digits(last) {
        return None;
    }
    Some((used.parse().ok()?, last.parse().ok()?))
}

/// Whether a reply is shaped like a colour-stack report: a CSI whose body is
/// `?`, then ends in `#Q`. No other reply the emulator writes has that shape.
#[must_use]
pub fn is_color_stack_report(reply: &[u8]) -> bool {
    let is_csi = reply.starts_with(b"\x1b[") || reply.starts_with(&[0x9b]);
    is_csi
        && reply_body(reply).is_ok_and(|(_, body)| body.starts_with(b"?") && body.ends_with(b"#Q"))
}

/// Check one colour-stack report from the reply alone.
///
/// `used <= last <= COLOR_STACK_DEPTH`: the pointer is raised only together
/// with the high-water mark, never above the stack depth, and cleared with it.
///
/// # Errors
///
/// The first rule broken, as a [`ColorStackViolation`].
pub fn check_color_stack_report(reply: &[u8]) -> Result<(), ColorStackViolation> {
    let (used, last) = parse_color_stack_report(reply).ok_or(ColorStackViolation::Malformed)?;
    if used > last {
        return Err(ColorStackViolation::UsedAboveLast { used, last });
    }
    if last > COLOR_STACK_DEPTH {
        return Err(ColorStackViolation::LastAboveCap { last });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn well_formed_replies_are_accepted_in_both_framings() {
        let accepted: [&[u8]; 8] = [
            b"\x1b]21;foreground=rgb:ff/00/00\x1b\\",
            b"\x9d21;foreground=rgb:ff/00/00\x9c",
            b"\x1b]21;cursor_text=;visual_bell=\x1b\\",
            b"\x1b]21;0=rgb:00/00/00;255=rgb:ab/cd/ef\x1b\\",
            b"\x1b]21;unknown=bm9uc2Vuc2U;background=rgb:00/00/ff\x1b\\",
            b"\x1b]21;unknown=a+/Z\x07",
            b"\x1b]21;selection_background=rgb:01/02/03;selection_foreground=\x1b\\",
            b"\x1b]21;cursor=rgb:0a/b0/5c\x1b\\",
        ];
        for reply in accepted {
            assert!(is_color_control_reply(reply), "{reply:?}");
            assert_eq!(check_color_control_reply(reply), Ok(()), "{reply:?}");
        }
    }

    #[test]
    fn palette_keys_may_carry_leading_zeros() {
        for key in ["0", "00", "000", "007", "0007", "00255", "255"] {
            let reply = format!("\x1b]21;{key}=rgb:00/00/00\x1b\\");
            assert_eq!(check_color_control_reply(reply.as_bytes()), Ok(()), "{key}");
        }
        let long = format!("\x1b]21;{}7=\x1b\\", "0".repeat(5000));
        assert_eq!(check_color_control_reply(long.as_bytes()), Ok(()));
    }

    #[test]
    fn a_body_over_the_bound_is_rejected() {
        // Two fields so both base64 values have a valid length (a multiple of
        // 4) while the body sits exactly at the bound.
        let overhead = "21;unknown=;unknown=".len();
        let first = 4;
        let second = MAX_COLOR_CONTROL_REPLY_BODY - overhead - first;
        let build = |second: usize| {
            format!(
                "\x1b]21;unknown={};unknown={}\x1b\\",
                "A".repeat(first),
                "A".repeat(second)
            )
        };
        let ok = build(second);
        assert_eq!(check_color_control_reply(ok.as_bytes()), Ok(()));
        let long = build(second + 4);
        assert_eq!(
            check_color_control_reply(long.as_bytes()),
            Err(ColorControlViolation::TooLong {
                len: MAX_COLOR_CONTROL_REPLY_BODY + 4
            })
        );
    }

    #[test]
    fn an_unpadded_base64_length_of_one_mod_four_is_rejected() {
        for reply in [
            &b"\x1b]21;unknown=A\x1b\\"[..],
            b"\x1b]21;unknown=AAAAA\x1b\\",
        ] {
            assert_eq!(
                check_color_control_reply(reply),
                Err(ColorControlViolation::BadValue { field: 0 }),
                "{reply:?}"
            );
        }
        for reply in [
            &b"\x1b]21;unknown=eA\x1b\\"[..],
            b"\x1b]21;unknown=a+/Z\x07",
        ] {
            assert_eq!(check_color_control_reply(reply), Ok(()), "{reply:?}");
        }
    }

    /// The reply body to an OSC 21 sequence made of `fields`, through the
    /// emulator, and the length of the sequence body (`21;...`) that drew it.
    fn reply_body_to(fields: &[u8]) -> Vec<(Vec<u8>, usize)> {
        use freminal_terminal_emulator::interface::TerminalEmulator;

        let mut input = b"\x1b]21;".to_vec();
        input.extend_from_slice(fields);
        input.extend_from_slice(b"\x1b\\");
        let sequence_body = "21;".len() + fields.len();
        let (mut emulator, write_rx) = TerminalEmulator::new_headless(None);
        assert!(emulator.set_win_size(80, 24, 8, 16).is_ok());
        emulator.handle_incoming_data(&input);
        write_rx
            .try_iter()
            .filter_map(|write| match write {
                freminal_common::pty_write::PtyWrite::Write(reply)
                    if is_color_control_reply(&reply) =>
                {
                    let (_, body) = reply_body(&reply).expect("framed reply");
                    Some((body.to_vec(), sequence_body))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_worst_field_is_a_one_byte_unknown_key_at_eleven_bytes_per_two() {
        // 512 fields is the parser's field limit.
        let fields: Vec<u8> = std::iter::repeat_n(&b"x;"[..], 512)
            .flatten()
            .copied()
            .collect();
        let fields = &fields[..fields.len() - 1];
        let replies = reply_body_to(fields);
        assert_eq!(replies.len(), 1);
        let (body, sequence_body) = &replies[0];
        // `21;` plus 512 x `unknown=eA` and 511 separators.
        assert_eq!(body.len(), 3 + 512 * 10 + 511);
        // Within eleven reply bytes per two sequence bytes, and the bound.
        assert!(body.len() * 2 <= (sequence_body + 1) * 11);
        assert!(body.len() <= MAX_COLOR_CONTROL_REPLY_BODY);
        assert_eq!(check_color_control_reply(&replies_reply(body)), Ok(()));
    }

    /// Wrap `body` as a 7-bit OSC reply.
    fn replies_reply(body: &[u8]) -> Vec<u8> {
        let mut reply = b"\x1b]".to_vec();
        reply.extend_from_slice(body);
        reply.extend_from_slice(b"\x1b\\");
        reply
    }

    #[test]
    fn no_field_kind_draws_more_than_eleven_reply_bytes_per_two_input_bytes() {
        let mut fields: Vec<Vec<u8>> = Vec::new();
        for len in 1..=40usize {
            fields.push(vec![b'k'; len]);
            let mut with_value = vec![b'k'; len];
            with_value.extend_from_slice(b"=?");
            fields.push(with_value);
        }
        for key in [
            "0",
            "1",
            "255",
            "007",
            "000",
            "00255",
            "foreground",
            "background",
            "cursor",
            "cursor_text",
            "selection_background",
            "selection_foreground",
            "visual_bell",
        ] {
            fields.push(format!("{key}=?").into_bytes());
        }
        for field in fields {
            // Repeat one kind of field many times, as a hostile sender would.
            let mut sequence: Vec<u8> = Vec::new();
            for _ in 0..200 {
                sequence.extend_from_slice(&field);
                sequence.push(b';');
            }
            sequence.pop();
            let replies = reply_body_to(&sequence);
            for (body, sequence_body) in replies {
                // The ratio is per sequence byte; the leading `21;` is in both.
                assert!(
                    body.len() * 2 <= sequence_body * 11,
                    "{:?}: {} reply bytes for {} sequence bytes",
                    String::from_utf8_lossy(&field),
                    body.len(),
                    sequence_body
                );
                assert_eq!(check_color_control_reply(&replies_reply(&body)), Ok(()));
            }
        }
    }

    #[test]
    fn the_bound_is_derived_from_the_cap() {
        assert_eq!(
            MAX_COLOR_CONTROL_REPLY_BODY,
            MAX_OSC_COLOR_CONTROL_BYTES / 2 * 11
        );
        // n fields of one-byte unknown keys fit the cap when 2 + 2n bytes do,
        // and draw 11n + 2 reply bytes.
        let most_fields = (MAX_OSC_COLOR_CONTROL_BYTES - 2) / 2;
        assert!(11 * most_fields + 2 <= MAX_COLOR_CONTROL_REPLY_BODY);
    }

    #[test]
    fn colour_stack_reports_are_recognised_in_both_framings() {
        for reply in [&b"\x1b[?0;0#Q"[..], b"\x9b?3;7#Q", b"\x1b[?10;10#Q"] {
            assert!(is_color_stack_report(reply), "{reply:?}");
            assert_eq!(check_color_stack_report(reply), Ok(()), "{reply:?}");
        }
        assert_eq!(parse_color_stack_report(b"\x1b[?3;7#Q"), Some((3, 7)));
        for reply in [
            &b"\x1b[0n"[..],
            b"\x1b]21;cursor=\x1b\\",
            b"\x1b[?0;0c",
            b"\x1b[1;2#Q",
        ] {
            assert!(!is_color_stack_report(reply), "{reply:?}");
        }
    }

    #[test]
    fn a_colour_stack_report_with_used_above_last_is_rejected() {
        assert_eq!(
            check_color_stack_report(b"\x1b[?3;2#Q"),
            Err(ColorStackViolation::UsedAboveLast { used: 3, last: 2 })
        );
    }

    #[test]
    fn a_colour_stack_report_above_the_depth_is_rejected() {
        assert_eq!(
            check_color_stack_report(b"\x1b[?10;11#Q"),
            Err(ColorStackViolation::LastAboveCap { last: 11 })
        );
        assert_eq!(check_color_stack_report(b"\x1b[?10;10#Q"), Ok(()));
    }

    #[test]
    fn a_malformed_colour_stack_report_is_rejected() {
        for reply in [
            &b"\x1b[?;1#Q"[..],
            b"\x1b[?1;#Q",
            b"\x1b[?1#Q",
            b"\x1b[?1;2;3#Q",
            b"\x1b[?a;1#Q",
            b"\x1b[?-1;1#Q",
            b"\x1b[?99999999999999999999999;1#Q",
            b"\x1b[1;2#Q",
        ] {
            assert_eq!(
                check_color_stack_report(reply),
                Err(ColorStackViolation::Malformed),
                "{reply:?}"
            );
        }
    }

    #[test]
    fn only_osc_21_replies_are_selected() {
        assert!(!is_color_control_reply(b"\x1b]11;rgb:0000/0000/0000\x1b\\"));
        assert!(!is_color_control_reply(b"\x1b]210;x\x1b\\"));
        assert!(!is_color_control_reply(b"\x1b[0n"));
        // A cursor position report on row 21 has a body that starts `21;` too.
        assert!(!is_color_control_reply(b"\x1b[21;12R"));
        assert!(!is_color_control_reply(b"\x9b21;12R"));
        assert!(!is_color_control_reply(b""));
    }

    #[test]
    fn a_non_printable_byte_is_rejected_with_its_offset() {
        assert_eq!(
            check_color_control_reply("\x1b]21;unknown=a\u{e9}\x1b\\".as_bytes()),
            Err(ColorControlViolation::NotPrintableAscii { offset: 12 })
        );
        assert_eq!(
            check_color_control_reply(b"\x1b]21;cursor=\x7f\x1b\\"),
            Err(ColorControlViolation::NotPrintableAscii { offset: 10 }),
        );
    }

    #[test]
    fn a_field_without_equals_is_rejected() {
        assert_eq!(
            check_color_control_reply(b"\x1b]21;foreground=;cursor\x1b\\"),
            Err(ColorControlViolation::FieldWithoutEquals { field: 1 })
        );
        assert_eq!(
            check_color_control_reply(b"\x1b]21;\x1b\\"),
            Err(ColorControlViolation::FieldWithoutEquals { field: 0 })
        );
    }

    #[test]
    fn bad_keys_are_rejected() {
        for reply in [
            &b"\x1b]21;Foreground=rgb:00/00/00\x1b\\"[..],
            b"\x1b]21;256=rgb:00/00/00\x1b\\",
            b"\x1b]21;0256=rgb:00/00/00\x1b\\",
            b"\x1b]21;-1=rgb:00/00/00\x1b\\",
            b"\x1b]21;=rgb:00/00/00\x1b\\",
            b"\x1b]21;nonsense=?\x1b\\",
        ] {
            assert_eq!(
                check_color_control_reply(reply),
                Err(ColorControlViolation::BadKey { field: 0 }),
                "{reply:?}"
            );
        }
    }

    #[test]
    fn bad_values_are_rejected() {
        for reply in [
            &b"\x1b]21;foreground=#ff0000\x1b\\"[..],
            b"\x1b]21;foreground=rgb:FF/00/00\x1b\\",
            b"\x1b]21;foreground=rgb:ff/00\x1b\\",
            b"\x1b]21;foreground=rgb:ff/00/00/00\x1b\\",
            b"\x1b]21;foreground=rgb:ffff/00/00\x1b\\",
            b"\x1b]21;foreground=rgb:ff/0g/00\x1b\\",
            b"\x1b]21;foreground=?\x1b\\",
            b"\x1b]21;unknown=\x1b\\",
            b"\x1b]21;unknown=bm9u==\x1b\\",
            b"\x1b]21;unknown=a b\x1b\\",
        ] {
            assert_eq!(
                check_color_control_reply(reply),
                Err(ColorControlViolation::BadValue { field: 0 }),
                "{reply:?}"
            );
        }
    }

    #[test]
    fn transparent_replies_are_accepted_in_their_exact_forms() {
        for reply in [
            &b"\x1b]21;transparent_background_color1=\x1b\\"[..],
            b"\x1b]21;transparent_background_color7=rgb:ff/00/00@0.5000\x1b\\",
            b"\x9d21;transparent_background_color3=rgb:0a/b0/5c@1.0000\x9c",
            b"\x1b]21;transparent_background_color2=rgb:00/00/00@0.0000\x07",
            b"\x1b]21;foreground=rgb:00/00/00;transparent_background_color4=;unknown=eA\x1b\\",
            b"\x1b]21;transparent_background_color01=;transparent_background_color007=rgb:ff/00/00@0.5000\x1b\\",
        ] {
            assert_eq!(check_color_control_reply(reply), Ok(()), "{reply:?}");
        }
        let long = format!(
            "\x1b]21;transparent_background_color{}7=\x1b\\",
            "0".repeat(5000)
        );
        assert_eq!(check_color_control_reply(long.as_bytes()), Ok(()));
    }

    #[test]
    fn transparent_keys_outside_one_to_seven_are_rejected() {
        // Answered `unknown=<base64>` by the emulator, never by name.
        for digits in ["0", "8", "10", "00", "08", "010", "1x", ""] {
            let reply = format!("\x1b]21;transparent_background_color{digits}=\x1b\\");
            assert_eq!(
                check_color_control_reply(reply.as_bytes()),
                Err(ColorControlViolation::BadKey { field: 0 }),
                "{reply:?}"
            );
        }
    }

    #[test]
    fn transparent_replies_in_any_other_form_are_rejected() {
        let key = |digit: &str| format!("transparent_background_color{digit}");
        let rejected: Vec<(String, ColorControlViolation)> = vec![
            // The value forms.
            (
                format!("{}=?", key("1")),
                ColorControlViolation::BadValue { field: 0 },
            ),
            (
                format!("{}=rgb:ff/00/00", key("1")),
                ColorControlViolation::BadValue { field: 0 },
            ),
            (
                format!("{}=@0.5000", key("1")),
                ColorControlViolation::BadValue { field: 0 },
            ),
            (
                format!("{}=red@0.5000", key("1")),
                ColorControlViolation::BadValue { field: 0 },
            ),
            (
                format!("{}=rgb:FF/00/00@0.5000", key("1")),
                ColorControlViolation::BadValue { field: 0 },
            ),
            (
                format!("{}=rgb:ff/00@0.5000", key("1")),
                ColorControlViolation::BadValue { field: 0 },
            ),
            (
                format!("{}=rgb:ff/00/00@", key("1")),
                ColorControlViolation::BadValue { field: 0 },
            ),
            (
                format!("{}=rgb:ff/00/00@0.5", key("1")),
                ColorControlViolation::BadValue { field: 0 },
            ),
            (
                format!("{}=rgb:ff/00/00@0.50000", key("1")),
                ColorControlViolation::BadValue { field: 0 },
            ),
            (
                format!("{}=rgb:ff/00/00@.5000", key("1")),
                ColorControlViolation::BadValue { field: 0 },
            ),
            (
                format!("{}=rgb:ff/00/00@-0.5000", key("1")),
                ColorControlViolation::BadValue { field: 0 },
            ),
            (
                format!("{}=rgb:ff/00/00@1.0001", key("1")),
                ColorControlViolation::BadValue { field: 0 },
            ),
            (
                format!("{}=rgb:ff/00/00@2.0000", key("1")),
                ColorControlViolation::BadValue { field: 0 },
            ),
            (
                format!("{}=rgb:ff/00/00@0.5e0", key("1")),
                ColorControlViolation::BadValue { field: 0 },
            ),
            (
                format!("{}=rgb:ff/00/00@NaN", key("1")),
                ColorControlViolation::BadValue { field: 0 },
            ),
            (
                format!("{}=rgb:ff/00/00@0.5000@0.5000", key("1")),
                ColorControlViolation::BadValue { field: 0 },
            ),
        ];
        for (field, violation) in rejected {
            let reply = format!("\x1b]21;{field}\x1b\\");
            assert_eq!(
                check_color_control_reply(reply.as_bytes()),
                Err(violation),
                "{reply:?}"
            );
        }
    }

    #[test]
    fn the_emulator_answers_every_delivered_transparency_in_the_accepted_forms() {
        use freminal_terminal_emulator::interface::TerminalEmulator;

        let mut query = b"\x1b]21;".to_vec();
        for number in 0..=9u8 {
            query.extend_from_slice(format!("transparent_background_color{number}=?;").as_bytes());
        }
        query.extend_from_slice(b"transparent_background_color1=red@0.5;");
        query.extend_from_slice(b"transparent_background_color2=red@-1;");
        query.extend_from_slice(b"transparent_background_color3=;");
        query.extend_from_slice(b"transparent_background_color4;");
        for number in 1..=7u8 {
            query.extend_from_slice(format!("transparent_background_color{number}=?;").as_bytes());
        }
        query.extend_from_slice(
            b"transparent_background_color007=?;transparent_background_color01=?;transparent_background_color08=?;",
        );
        query.extend_from_slice(b"foreground=?\x1b\\");
        let mut named = 0usize;
        for window in 0..=u8::try_from(WINDOW_OPACITIES.len()).unwrap_or(0) {
            for configured in [0u8, 0x7f, 0x55, 0x2a] {
                let (mut emulator, write_rx) = TerminalEmulator::new_headless(None);
                assert!(emulator.set_win_size(80, 24, 8, 16).is_ok());
                emulator
                    .internal
                    .handler
                    .set_background_transparency(background_transparency(window, configured));
                emulator.handle_incoming_data(&query);
                for write in write_rx.try_iter() {
                    if let freminal_common::pty_write::PtyWrite::Write(reply) = write
                        && is_color_control_reply(&reply)
                    {
                        assert_eq!(check_color_control_reply(&reply), Ok(()), "{reply:?}");
                        named += String::from_utf8_lossy(&reply)
                            .matches("transparent_background_color")
                            .count();
                    }
                }
            }
        }
        assert!(named > 0, "no reply named a transparent key");
    }

    #[test]
    fn the_transparent_seeds_reach_replies_the_oracle_accepts() {
        for name in [
            "osc21_transparent_set_query_unset_reset",
            "osc21_transparent_alpha_forms",
            "osc21_transparent_index_out_of_range",
            "osc21_transparent_mixed_with_existing_keys",
            "osc21_transparent_with_colour_stack",
            "osc21_transparent_s8c1t_framing",
        ] {
            let (replies, _) = run_seed(name);
            assert!(!replies.is_empty(), "{name} produced no OSC 21 reply");
            for reply in &replies {
                assert_eq!(check_color_control_reply(reply), Ok(()), "{name}");
            }
            let named = replies
                .iter()
                .filter(|reply| {
                    String::from_utf8_lossy(reply).contains("transparent_background_color")
                })
                .count();
            assert!(named > 0, "{name} never got a transparent key answered");
        }
    }

    #[test]
    fn an_unframed_reply_is_rejected() {
        assert_eq!(
            check_color_control_reply(b"21;foreground="),
            Err(ColorControlViolation::Unframed)
        );
    }

    /// Feed a committed `terminal_state` seed through the emulator the way the
    /// target does, and return the `21;` replies and the colour-stack reports.
    fn run_seed(name: &str) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
        use freminal_terminal_emulator::interface::TerminalEmulator;

        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("seeds/terminal_state")
            .join(name);
        let data = crate::corpus_files::read(&path);
        let [cols_byte, rows_byte, seed, stream @ ..] = data.as_slice() else {
            panic!("seed {name} has no header");
        };
        let (cols, rows) = crate::grid_size(*cols_byte, *rows_byte);
        let (mut emulator, write_rx) = TerminalEmulator::new_headless(None);
        assert!(emulator.set_win_size(cols, rows, 8, 16).is_ok());
        emulator
            .internal
            .handler
            .set_background_transparency(background_transparency(*seed, *cols_byte));
        let mut replies = Vec::new();
        let mut reports = Vec::new();
        for chunk in crate::split_chunks(*seed, 4, stream) {
            emulator.handle_incoming_data(chunk);
            emulator.internal.window_commands.clear();
            for write in write_rx.try_iter() {
                if let freminal_common::pty_write::PtyWrite::Write(reply) = write {
                    if is_color_control_reply(&reply) {
                        replies.push(reply);
                    } else if is_color_stack_report(&reply) {
                        reports.push(reply);
                    }
                }
            }
        }
        (replies, reports)
    }

    #[test]
    fn the_color_seeds_reach_osc_21_replies_and_the_stack() {
        for name in [
            "color_stack_push_modify_pop",
            "color_stack_eleven_pushes_report_eleven_pops",
            "color_stack_indexed_store_restore",
            "osc21_queries_interleaved_with_da1",
            "osc21_dynamic_cursor_decscnm_sgr7",
            "color_stack_ris_and_decstr",
            "color_stack_across_alternate_screen",
            "osc21_600_fields_with_stack",
        ] {
            let (replies, reports) = run_seed(name);
            assert!(!replies.is_empty(), "{name} produced no OSC 21 reply");
            for reply in &replies {
                assert_eq!(check_color_control_reply(reply), Ok(()), "{name}");
            }
            for report in &reports {
                assert_eq!(check_color_stack_report(report), Ok(()), "{name}");
            }
            if name.starts_with("color_stack") {
                assert!(!reports.is_empty(), "{name} never reported the stack");
            }
        }
        let (_, reports) = run_seed("color_stack_eleven_pushes_report_eleven_pops");
        let highest = reports
            .iter()
            .filter_map(|report| parse_color_stack_report(report))
            .map(|(_, last)| last)
            .max();
        assert_eq!(highest, Some(COLOR_STACK_DEPTH));
    }
}
