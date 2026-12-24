// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use crate::ansi::{ParserOutcome, parse_param_as};
use crate::ansi_components::csi_commands::sgr::{UnknownColourType, parse_sgr_values};
use crate::ansi_components::tracer::lossy_sequence_for_log_bounded;
use freminal_common::buffer_states::terminal_output::{RectangleParams, TerminalOutput};
use freminal_common::sgr::SelectGraphicRendition;

/// The most values one DECCARA sequence runs: the four rectangle values and
/// the attribute values together, with `;`- and `:`-separated values counted
/// alike.
///
/// xterm keeps 30 (`NPARAM`, `ptyx.h`) and runs the truncated list. This cap
/// is larger so that kitty-style colon colours (`38:2::r:g:b` is six values)
/// fit. Values past the cap are dropped and the rest still run. Unlike xterm's
/// parser, later digits are not folded into the last kept value, so the kept
/// values never depend on bytes past the cap.
pub const MAX_DECCARA_PARAMS: usize = 256;

/// DECCARA — Change Attributes in Rectangular Area
/// (`CSI Pt ; Pl ; Pb ; Pr ; Ps1 ; ... $ r`)
///
/// The first four values are the rectangle's top, left, bottom and right
/// (1-based); an absent value or 0 is the default and is resolved against the
/// screen by the buffer. The remaining values are SGR parameters, parsed by
/// the SGR parser, so every attribute `CSI m` accepts works, colon forms
/// included. Anything the SGR parser rejects is dropped and the rest still
/// apply (VT510: DECCARA ignores other parameter values). That includes a
/// colour whose type is neither `2` nor `5`: only that colour is dropped, and
/// the values after it still apply, unlike `CSI m`, where an unknown colour
/// type ends the whole sequence. In semicolon form the dropped colour is the
/// `38`/`48`/`58` and the type value after it (so `38;9;4` is just the `4`);
/// in colon form it is the whole colon segment. xterm does the same: its
/// `parse_extended_colors` consumes only those two values for an unknown type,
/// and its DECCARA applies the rest. Absent attributes
/// mean SGR 0 (VT510, kitty), so `CSI $ r` resets the whole screen's
/// rendition.
///
/// A rectangle value that is not a number (a `:` sub-parameter or any other
/// non-digit) rejects the whole sequence: [`TerminalOutput::Invalid`] is
/// emitted and nothing changes. A value of digits too large for `usize`
/// is read as `usize::MAX`, which the buffer clamps to the origin area's edge
/// (VT510: a value past the page is the page edge; xterm clamps to 65535, then
/// to the page).
///
/// At most [`MAX_DECCARA_PARAMS`] values are read. The parameter bytes are cut
/// just before the separator that would start the next value, so nothing
/// allocated here grows with the input past the cap.
pub fn ansi_parser_inner_csi_finished_deccara(
    params: &[u8],
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    let params = limit_values(params);

    // Four rectangle values, then everything after the fourth `;`.
    let mut pieces = params.splitn(5, |b| *b == b';');
    let mut corners = [None; 4];
    for corner in &mut corners {
        let raw = pieces.next().unwrap_or_default();
        let value = match parse_param_as::<usize>(raw) {
            Ok(value) => value,
            // Digits too large for `usize`: the origin area's edge, after clamping.
            Err(_) if is_digits(raw) => Some(usize::MAX),
            Err(_) => {
                warn!(
                    "Invalid DECCARA command (CSI $ r); raw params: \"{}\"",
                    lossy_sequence_for_log_bounded(params)
                );
                output.push(TerminalOutput::Invalid);
                return ParserOutcome::Finished;
            }
        };
        *corner = value.filter(|v| *v != 0);
    }
    let [top, left, bottom, right] = corners;

    let attributes = pieces
        .next()
        .map_or_else(|| vec![SelectGraphicRendition::Reset], parse_attributes);

    output.push(TerminalOutput::ChangeAttributesInRectangle {
        area: RectangleParams {
            top,
            left,
            bottom,
            right,
        },
        attributes,
    });

    ParserOutcome::Finished
}

/// Whether `raw` is one or more ASCII digits.
fn is_digits(raw: &[u8]) -> bool {
    !raw.is_empty() && raw.iter().all(u8::is_ascii_digit)
}

/// The SGR values of `rest`, in order. Only real attributes are kept: a value
/// the SGR parser rejects emits no attribute.
fn parse_attributes(rest: &[u8]) -> Vec<SelectGraphicRendition> {
    let mut parsed = Vec::new();
    parse_sgr_values(rest, &mut parsed, UnknownColourType::SkipColour);
    parsed
        .into_iter()
        .filter_map(|output| match output {
            TerminalOutput::Sgr(sgr) => Some(sgr),
            _ => None,
        })
        .collect()
}

/// `params` cut just before the separator that would start value
/// [`MAX_DECCARA_PARAMS`] + 1. Both `;` and `:` start a value.
fn limit_values(params: &[u8]) -> &[u8] {
    let mut values = 1_usize;
    for (index, byte) in params.iter().enumerate() {
        if matches!(byte, b';' | b':') {
            if values == MAX_DECCARA_PARAMS {
                return params.get(..index).unwrap_or(params);
            }
            values += 1;
        }
    }
    params
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ansi_components::csi::{AnsiCsiParser, MAX_CSI_BYTES};
    use SelectGraphicRendition as Sgr;
    use freminal_common::buffer_states::fonts::UnderlineStyle;
    use freminal_common::colors::TerminalColor;

    fn parse(bytes: &[u8]) -> Vec<TerminalOutput> {
        let mut parser = AnsiCsiParser::new();
        let mut output = Vec::new();
        for &b in bytes {
            parser.ansiparser_inner_csi(b, &mut output);
        }
        output
    }

    fn change(
        top: Option<usize>,
        left: Option<usize>,
        bottom: Option<usize>,
        right: Option<usize>,
        attributes: Vec<Sgr>,
    ) -> Vec<TerminalOutput> {
        vec![TerminalOutput::ChangeAttributesInRectangle {
            area: RectangleParams {
                top,
                left,
                bottom,
                right,
            },
            attributes,
        }]
    }

    /// The attributes of a single DECCARA output.
    fn attributes_of(output: &[TerminalOutput]) -> &[Sgr] {
        match output {
            [TerminalOutput::ChangeAttributesInRectangle { attributes, .. }] => attributes,
            other => panic!("expected one DECCARA output, got {other:?}"),
        }
    }

    /// `1;1;5;5` followed by `count` copies of `;1`, then `tail`.
    fn body_with(count: usize, tail: &str) -> Vec<u8> {
        let mut body = String::from("1;1;5;5");
        body.push_str(&";1".repeat(count));
        body.push_str(tail);
        body.push_str("$r");
        body.into_bytes()
    }

    #[test]
    fn deccara_reads_the_rectangle_and_the_attributes() {
        assert_eq!(
            parse(b"2;3;4;5;1;4$r"),
            change(
                Some(2),
                Some(3),
                Some(4),
                Some(5),
                vec![Sgr::Bold, Sgr::Underline]
            )
        );
    }

    #[test]
    fn deccara_zero_and_absent_rectangle_values_are_defaults() {
        assert_eq!(
            parse(b"0;;0;7;1$r"),
            change(None, None, None, Some(7), vec![Sgr::Bold])
        );
    }

    #[test]
    fn deccara_without_parameters_resets_the_whole_screen() {
        assert_eq!(
            parse(b"$r"),
            change(None, None, None, None, vec![Sgr::Reset])
        );
    }

    #[test]
    fn deccara_with_only_the_rectangle_means_sgr_zero() {
        assert_eq!(
            parse(b"1;2;3;4$r"),
            change(Some(1), Some(2), Some(3), Some(4), vec![Sgr::Reset])
        );
        assert_eq!(
            parse(b"1;2$r"),
            change(Some(1), Some(2), None, None, vec![Sgr::Reset])
        );
    }

    #[test]
    fn deccara_empty_attributes_after_the_rectangle_mean_sgr_zero() {
        assert_eq!(
            parse(b"1;2;3;4;$r"),
            change(Some(1), Some(2), Some(3), Some(4), vec![Sgr::Reset])
        );
    }

    #[test]
    fn deccara_accepts_colon_form_attributes() {
        let output = parse(b"1;1;2;2;4:3;38:2::255:0:0$r");
        assert_eq!(
            attributes_of(&output),
            [
                Sgr::UnderlineWithStyle(UnderlineStyle::Curly),
                Sgr::Foreground(TerminalColor::Custom(255, 0, 0)),
            ]
        );
    }

    #[test]
    fn deccara_accepts_semicolon_form_colours() {
        let output = parse(b"1;1;2;2;38;5;196;48;2;1;2;3;58;2;9;8;7$r");
        assert_eq!(
            attributes_of(&output),
            [
                Sgr::Foreground(TerminalColor::PaletteIndex(196)),
                Sgr::Background(TerminalColor::Custom(1, 2, 3)),
                Sgr::UnderlineColor(TerminalColor::Custom(9, 8, 7)),
            ]
        );
    }

    #[test]
    fn deccara_drops_an_invalid_attribute_and_keeps_the_rest() {
        let output = parse(b"1;1;2;2;1;99999999999999999999;4$r");
        assert_eq!(attributes_of(&output), [Sgr::Bold, Sgr::Underline]);
    }

    #[test]
    fn deccara_unknown_colour_type_drops_only_that_colour() {
        for body in [
            &b"1;1;2;2;1;38;9;4$r"[..],
            b"1;1;2;2;1;48;9;4$r",
            b"1;1;2;2;1;58;9;4$r",
            b"1;1;2;2;1;38:9:1;4$r",
            b"1;1;2;2;1;48:9;4$r",
        ] {
            let output = parse(body);
            assert_eq!(
                attributes_of(&output),
                [Sgr::Bold, Sgr::Underline],
                "body {body:?}"
            );
        }
    }

    #[test]
    fn deccara_unknown_colour_type_at_the_end_keeps_what_came_before() {
        let output = parse(b"1;1;2;2;1;38;9$r");
        assert_eq!(attributes_of(&output), [Sgr::Bold]);
    }

    #[test]
    fn deccara_unknown_colour_type_consumes_only_its_type_value() {
        // xterm skips `38;9` and reads `1;2;3` as three attributes.
        let output = parse(b"1;1;2;2;38;9;1;4$r");
        assert_eq!(attributes_of(&output), [Sgr::Bold, Sgr::Underline]);
    }

    #[test]
    fn deccara_valid_colour_is_unchanged_by_an_unknown_one_rule() {
        let output = parse(b"1;1;2;2;1;38;5;9;4$r");
        assert_eq!(
            attributes_of(&output),
            [
                Sgr::Bold,
                Sgr::Foreground(TerminalColor::PaletteIndex(9)),
                Sgr::Underline,
            ]
        );
    }

    #[test]
    fn deccara_ignores_a_rectangle_value_that_is_not_a_number() {
        for body in [&b"1:2;1;5;5;1$r"[..], b"1;1;5:5;1$r", b"1;1;5;5:1;1$r"] {
            assert_eq!(parse(body), vec![TerminalOutput::Invalid], "body {body:?}");
        }
    }

    #[test]
    fn deccara_clamps_a_rectangle_value_too_large_for_usize() {
        assert_eq!(
            parse(b"1;99999999999999999999;5;5;1$r"),
            change(Some(1), Some(usize::MAX), Some(5), Some(5), vec![Sgr::Bold])
        );
        assert_eq!(
            parse(b"99999999999999999999;1;5;5;1$r"),
            change(Some(usize::MAX), Some(1), Some(5), Some(5), vec![Sgr::Bold])
        );
    }

    #[test]
    fn deccara_with_every_attribute_rejected_has_an_empty_list() {
        let output = parse(b"1;1;2;2;99999999999999999999$r");
        assert_eq!(attributes_of(&output), &[] as &[Sgr]);
    }

    #[test]
    fn deccara_with_a_misplaced_private_marker_is_unhandled() {
        // The router rejects the key before the handler sees the parameters.
        assert_eq!(parse(b"1;<;5;5;1$r"), vec![]);
    }

    #[test]
    fn deccara_keeps_exactly_the_cap_of_values() {
        // 4 rectangle values + 252 attributes = 256 values.
        let output = parse(&body_with(251, ";4"));
        let attributes = attributes_of(&output);
        assert_eq!(attributes.len(), MAX_DECCARA_PARAMS - 4);
        assert_eq!(attributes.last(), Some(&Sgr::Underline));
    }

    #[test]
    fn deccara_drops_the_value_past_the_cap_and_runs_the_rest() {
        // 257 values: the 257th (the underline) is dropped.
        let output = parse(&body_with(252, ";4"));
        let attributes = attributes_of(&output);
        assert_eq!(attributes.len(), MAX_DECCARA_PARAMS - 4);
        assert!(!attributes.contains(&Sgr::Underline));
        assert!(attributes.iter().all(|sgr| *sgr == Sgr::Bold));
    }

    #[test]
    fn deccara_cap_counts_colon_values() {
        // 254 values, then a six-value truecolour: only its first two fit.
        let output = parse(&body_with(250, ";38:2::255:0:0"));
        assert!(
            !attributes_of(&output)
                .iter()
                .any(|sgr| matches!(sgr, Sgr::Foreground(TerminalColor::Custom(..)))),
            "a colour cut by the cap must not be applied"
        );
    }

    #[test]
    fn deccara_cap_does_not_touch_a_rectangle_inside_it() {
        let output = parse(&body_with(300, ""));
        assert!(matches!(
            output.as_slice(),
            [TerminalOutput::ChangeAttributesInRectangle {
                area: RectangleParams {
                    top: Some(1),
                    left: Some(1),
                    bottom: Some(5),
                    right: Some(5)
                },
                ..
            }]
        ));
    }

    #[test]
    fn deccara_body_near_the_csi_byte_cap_keeps_at_most_the_value_cap() {
        let mut body = b"1;1;5;5".to_vec();
        while body.len() + 2 <= MAX_CSI_BYTES - 2 {
            body.extend_from_slice(b";1");
        }
        // Leave room for the intermediate and the final byte.
        assert!(body.len() + 2 <= MAX_CSI_BYTES);
        body.extend_from_slice(b"$r");

        let output = parse(&body);
        assert_eq!(attributes_of(&output).len(), MAX_DECCARA_PARAMS - 4);
    }
}
