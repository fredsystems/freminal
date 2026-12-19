// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Kitty multiple-cursors protocol (`CSI > SHAPE ; TYPE:COORDS ... SP q`).
//!
//! The parameter string arrives with its leading `>`. After it come
//! semicolon-separated elements. The first is `WHICH`: a shape (`0` clear, `1`
//! block, `2` beam, `3` underline, `29` follow the main cursor), a colour
//! (`30` text under the cursor, `40` the cursor) or a query (`100`, `101`);
//! empty means `0`. Every later element is one group, applied in order:
//!
//! - for a shape, `TYPE[:NUMBER]*`: type `0` is the main cursor, type `2`
//!   lists `y:x` pairs, type `4` lists `top:left:bottom:right` rectangles;
//! - for a colour, `SPACE[:VALUE]*` with the space `0` unset, `1` special,
//!   `2` sRGB or `5` indexed.
//!
//! Malformed input follows the specification where it speaks and otherwise
//! applies group by group:
//!
//! - a byte that is not a number (or a number that overflows) anywhere in the
//!   sequence fails the whole sequence;
//! - an unknown `WHICH`, any group after a query, or no group after a shape or
//!   colour does nothing;
//! - within a shape, a group of an unknown or empty type is ignored and the
//!   others still apply;
//! - a type-2 group ignores an odd trailing number, and a type-4 group with
//!   fewer than four numbers names the whole screen (the specification's
//!   "ignored as if not specified");
//! - within a colour, a group with an unknown or empty space, or with too few
//!   values, is ignored, and the last valid group wins.
//!
//! Coordinates are kept as written (a missing number is `0`) and are not
//! clipped or expanded here: the parser does not know the screen size.
//!
//! # Bounds
//!
//! The parser keeps no buffer sized from a wire number. The only growth is the
//! target list of a shape request, one entry per complete group of
//! coordinates, and the CSI body is already capped at [`MAX_CSI_BYTES`] before
//! dispatch. The cheapest target costs two body bytes (`0;`, or one `::` pair
//! of empty numbers), so a request carries at most
//! [`MAX_MULTI_CURSOR_TARGETS`] targets. Colour groups are read into a fixed
//! array and allocate nothing.

use crate::ansi::{ParserOutcome, parse_param_as};
use crate::ansi_components::csi::MAX_CSI_BYTES;
use crate::ansi_components::csi_commands::sgr_color::{SgrColorForm, parse_sgr_color};
use crate::ansi_components::tracer::lossy_sequence_for_log_bounded;
use crate::error::ParserFailures;
use freminal_common::buffer_states::multi_cursor::{
    CursorTarget, ExtraCursorColor, ExtraCursorColorTarget, ExtraCursorShape, MultiCursorAction,
    MultiCursorCommand, MultiCursorQuery,
};
use freminal_common::buffer_states::terminal_output::TerminalOutput;
use freminal_common::colors::TerminalColor;

/// The most targets one request can carry.
///
/// Every target costs at least two bytes of the CSI body (the group `0` and its
/// `;`, or a type-2 pair of two empty numbers), and the body is capped at
/// [`MAX_CSI_BYTES`], so this bounds the target list.
pub const MAX_MULTI_CURSOR_TARGETS: usize = MAX_CSI_BYTES / 2;

/// `WHICH` value of the cursors query.
const WHICH_QUERY_CURSORS: usize = 100;
/// `WHICH` value of the colours query.
const WHICH_QUERY_COLORS: usize = 101;
/// Colour spaces and colour-values read for one colour group: the space and at
/// most the three values `R:G:B`.
const COLOR_GROUP_VALUES: usize = 4;

/// Parse a kitty multiple-cursors request (`CSI > ... SP q`).
///
/// `params` is the parameter string including its leading `>`. A valid request
/// that does nothing emits [`TerminalOutput::Skipped`].
pub fn ansi_parser_inner_csi_finished_multi_cursor(
    params: &[u8],
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    let Some(body) = params.strip_prefix(b">") else {
        return invalid(params);
    };

    if body.is_empty() {
        output.push(TerminalOutput::MultiCursor(MultiCursorCommand::Query(
            MultiCursorQuery::Support,
        )));
        return ParserOutcome::Finished;
    }

    if !is_all_numeric(body) {
        return invalid(params);
    }

    let mut elements = body.split(|b| *b == b';');
    let which = number(elements.next().unwrap_or_default());
    let groups = elements;
    let has_groups = groups.clone().next().is_some();

    let command = match (which, has_groups) {
        (WHICH_QUERY_CURSORS, false) => Some(MultiCursorCommand::Query(MultiCursorQuery::Cursors)),
        (WHICH_QUERY_COLORS, false) => Some(MultiCursorCommand::Query(MultiCursorQuery::Colors)),
        (0 | 1 | 2 | 3 | 29, true) => shape_command(which, groups),
        (30, true) => color_command(ExtraCursorColorTarget::Text, groups),
        (40, true) => color_command(ExtraCursorColorTarget::Cursor, groups),
        _ => None,
    };

    output.push(command.map_or(TerminalOutput::Skipped, TerminalOutput::MultiCursor));
    ParserOutcome::Finished
}

/// The failure for a parameter string that is not a well-formed request. The
/// logged text is bounded.
fn invalid(params: &[u8]) -> ParserOutcome {
    ParserOutcome::InvalidParserFailure(ParserFailures::UnhandledMultiCursorCommand(
        lossy_sequence_for_log_bounded(params),
    ))
}

/// True if every `;`- and `:`-separated element is empty or a number that fits
/// a `usize`.
fn is_all_numeric(body: &[u8]) -> bool {
    body.split(|b| *b == b';').all(|group| {
        group
            .split(|b| *b == b':')
            .all(|element| parse_param_as::<usize>(element).is_ok())
    })
}

/// An element already checked by [`is_all_numeric`]; empty is `0`.
fn number(element: &[u8]) -> usize {
    parse_param_as::<usize>(element).ok().flatten().unwrap_or(0)
}

/// An element that must be present and non-empty, such as a coordinate type or
/// a colour space.
fn present_number(element: &[u8]) -> Option<usize> {
    parse_param_as::<usize>(element).ok().flatten()
}

/// Build a shape request from its groups, or `None` if no group names a cell.
fn shape_command<'a>(
    which: usize,
    groups: impl Iterator<Item = &'a [u8]>,
) -> Option<MultiCursorCommand> {
    let action = match which {
        0 => MultiCursorAction::Clear,
        shape => MultiCursorAction::Set(ExtraCursorShape::from_wire(shape)?),
    };

    let mut targets = Vec::new();
    for group in groups {
        push_group_targets(group, &mut targets);
    }

    if targets.is_empty() {
        None
    } else {
        Some(MultiCursorCommand::SetShape { action, targets })
    }
}

/// Append the targets one coordinate group names.
fn push_group_targets(group: &[u8], targets: &mut Vec<CursorTarget>) {
    let mut elements = group.split(|b| *b == b':');
    let Some(kind) = elements.next().and_then(present_number) else {
        return;
    };

    match kind {
        0 => targets.push(CursorTarget::MainCursor),
        2 => {
            while let (Some(row), Some(col)) = (elements.next(), elements.next()) {
                targets.push(CursorTarget::Point {
                    row: number(row),
                    col: number(col),
                });
            }
        }
        4 => {
            if elements.clone().count() < 4 {
                targets.push(CursorTarget::FullScreen);
                return;
            }
            while let (Some(top), Some(left), Some(bottom), Some(right)) = (
                elements.next(),
                elements.next(),
                elements.next(),
                elements.next(),
            ) {
                targets.push(CursorTarget::Rect {
                    top: number(top),
                    left: number(left),
                    bottom: number(bottom),
                    right: number(right),
                });
            }
        }
        _ => {}
    }
}

/// Build a colour request from its groups: the last valid group wins.
fn color_command<'a>(
    which: ExtraCursorColorTarget,
    groups: impl Iterator<Item = &'a [u8]>,
) -> Option<MultiCursorCommand> {
    groups
        .filter_map(parse_color_group)
        .last()
        .map(|color| MultiCursorCommand::SetColor { which, color })
}

/// Parse one colour group, `SPACE[:VALUE]*`, or `None` if it is incomplete or
/// names an unknown space.
fn parse_color_group(group: &[u8]) -> Option<ExtraCursorColor> {
    let mut values = [None; COLOR_GROUP_VALUES];
    let mut len = 0;
    for (slot, element) in values.iter_mut().zip(group.split(|b| *b == b':')) {
        *slot = present_number(element);
        len += 1;
    }
    let values = values.get(..len)?;

    match values.first().copied().flatten()? {
        0 => Some(ExtraCursorColor::Unset),
        1 => Some(ExtraCursorColor::Special),
        2 | 5 => {
            let parsed = parse_sgr_color(values, SgrColorForm::Semicolon).ok()?;
            match parsed.color {
                TerminalColor::PaletteIndex(index) => Some(ExtraCursorColor::Indexed(index)),
                TerminalColor::Custom(r, g, b) => Some(ExtraCursorColor::Rgb(r, g, b)),
                _ => None,
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parse a parameter string, returning the outcome and the output.
    fn run(params: &[u8]) -> (ParserOutcome, Vec<TerminalOutput>) {
        let mut output = Vec::new();
        let outcome = ansi_parser_inner_csi_finished_multi_cursor(params, &mut output);
        (outcome, output)
    }

    /// Parse a valid request and return its single output.
    fn parsed(params: &[u8]) -> TerminalOutput {
        let (outcome, mut output) = run(params);
        assert_eq!(outcome, ParserOutcome::Finished, "params {params:?}");
        assert_eq!(output.len(), 1, "params {params:?}");
        output.remove(0)
    }

    fn set(shape: ExtraCursorShape, targets: Vec<CursorTarget>) -> TerminalOutput {
        TerminalOutput::MultiCursor(MultiCursorCommand::SetShape {
            action: MultiCursorAction::Set(shape),
            targets,
        })
    }

    fn point(row: usize, col: usize) -> CursorTarget {
        CursorTarget::Point { row, col }
    }

    fn color(which: ExtraCursorColorTarget, color: ExtraCursorColor) -> TerminalOutput {
        TerminalOutput::MultiCursor(MultiCursorCommand::SetColor { which, color })
    }

    fn query(query: MultiCursorQuery) -> TerminalOutput {
        TerminalOutput::MultiCursor(MultiCursorCommand::Query(query))
    }

    // ── queries ─────────────────────────────────────────────────────────────

    #[test]
    fn bare_params_are_the_support_query() {
        assert_eq!(parsed(b">"), query(MultiCursorQuery::Support));
    }

    #[test]
    fn which_100_and_101_alone_are_queries() {
        assert_eq!(parsed(b">100"), query(MultiCursorQuery::Cursors));
        assert_eq!(parsed(b">101"), query(MultiCursorQuery::Colors));
    }

    #[test]
    fn queries_with_groups_do_nothing() {
        for params in [&b">100;2:1:1"[..], b">101;0", b">100;", b">101;;"] {
            assert_eq!(parsed(params), TerminalOutput::Skipped, "{params:?}");
        }
    }

    // ── spec examples ───────────────────────────────────────────────────────

    #[test]
    fn spec_example_follow_main_at_a_point() {
        assert_eq!(
            parsed(b">29;2:4:5"),
            set(ExtraCursorShape::FollowMain, vec![point(4, 5)])
        );
    }

    #[test]
    fn spec_example_block_at_a_point() {
        assert_eq!(
            parsed(b">1;2:7:1"),
            set(ExtraCursorShape::Block, vec![point(7, 1)])
        );
    }

    #[test]
    fn spec_example_beam_at_a_point() {
        assert_eq!(
            parsed(b">2;2:7:3"),
            set(ExtraCursorShape::Beam, vec![point(7, 3)])
        );
    }

    #[test]
    fn spec_example_underline_at_two_groups() {
        assert_eq!(
            parsed(b">3;2:7:5;2:7:7"),
            set(ExtraCursorShape::Underline, vec![point(7, 5), point(7, 7)])
        );
    }

    #[test]
    fn spec_example_point_group_and_rectangle_group() {
        // The rectangle group `5:6:7:8` is one complete rectangle (top 5, left
        // 6, bottom 7, right 8) after the type `4`.
        assert_eq!(
            parsed(b">1;2:3:4;4:5:6:7:8"),
            set(
                ExtraCursorShape::Block,
                vec![
                    point(3, 4),
                    CursorTarget::Rect {
                        top: 5,
                        left: 6,
                        bottom: 7,
                        right: 8,
                    },
                ]
            )
        );
    }

    #[test]
    fn spec_example_clear_with_full_screen_rectangle() {
        assert_eq!(
            parsed(b">0;4"),
            TerminalOutput::MultiCursor(MultiCursorCommand::SetShape {
                action: MultiCursorAction::Clear,
                targets: vec![CursorTarget::FullScreen],
            })
        );
    }

    #[test]
    fn type_0_is_the_main_cursor_and_ignores_following_numbers() {
        for params in [&b">1;0"[..], b">1;0:5:6"] {
            assert_eq!(
                parsed(params),
                set(ExtraCursorShape::Block, vec![CursorTarget::MainCursor]),
                "{params:?}"
            );
        }
    }

    // ── coordinate groups ───────────────────────────────────────────────────

    #[test]
    fn type_2_lists_every_complete_pair() {
        assert_eq!(
            parsed(b">1;2:1:2:3:4:5:6"),
            set(
                ExtraCursorShape::Block,
                vec![point(1, 2), point(3, 4), point(5, 6)]
            )
        );
    }

    #[test]
    fn type_2_ignores_an_odd_trailing_number() {
        assert_eq!(
            parsed(b">1;2:1:2:3"),
            set(ExtraCursorShape::Block, vec![point(1, 2)])
        );
    }

    #[test]
    fn type_2_with_only_an_odd_number_names_nothing() {
        assert_eq!(parsed(b">1;2:7"), TerminalOutput::Skipped);
        assert_eq!(parsed(b">1;2"), TerminalOutput::Skipped);
    }

    #[test]
    fn type_2_missing_numbers_are_zero() {
        assert_eq!(
            parsed(b">1;2::5:3:"),
            set(ExtraCursorShape::Block, vec![point(0, 5), point(3, 0)])
        );
    }

    #[test]
    fn type_4_with_one_to_three_numbers_is_the_full_screen() {
        for params in [
            &b">1;4"[..],
            b">1;4:1",
            b">1;4:1:2",
            b">1;4:1:2:3",
            b">1;4:",
        ] {
            assert_eq!(
                parsed(params),
                set(ExtraCursorShape::Block, vec![CursorTarget::FullScreen]),
                "{params:?}"
            );
        }
    }

    #[test]
    fn type_4_one_quad_is_one_rectangle() {
        assert_eq!(
            parsed(b">1;4:1:2:3:4"),
            set(
                ExtraCursorShape::Block,
                vec![CursorTarget::Rect {
                    top: 1,
                    left: 2,
                    bottom: 3,
                    right: 4,
                }]
            )
        );
    }

    #[test]
    fn type_4_ignores_a_remainder_of_one_to_three_numbers() {
        assert_eq!(
            parsed(b">1;4:1:1:2:2:9"),
            set(
                ExtraCursorShape::Block,
                vec![CursorTarget::Rect {
                    top: 1,
                    left: 1,
                    bottom: 2,
                    right: 2,
                }]
            )
        );
        for params in [&b">1;4:1:1:2:2:9:9"[..], b">1;4:1:1:2:2:9:9:9"] {
            assert_eq!(
                parsed(params),
                set(
                    ExtraCursorShape::Block,
                    vec![CursorTarget::Rect {
                        top: 1,
                        left: 1,
                        bottom: 2,
                        right: 2,
                    }]
                ),
                "{params:?}"
            );
        }
    }

    #[test]
    fn type_4_lists_every_complete_quad() {
        assert_eq!(
            parsed(b">1;4:1:1:2:2:3:3:4:4"),
            set(
                ExtraCursorShape::Block,
                vec![
                    CursorTarget::Rect {
                        top: 1,
                        left: 1,
                        bottom: 2,
                        right: 2,
                    },
                    CursorTarget::Rect {
                        top: 3,
                        left: 3,
                        bottom: 4,
                        right: 4,
                    },
                ]
            )
        );
    }

    #[test]
    fn type_4_keeps_zero_and_inverted_bounds_for_the_handler_to_clip() {
        assert_eq!(
            parsed(b">1;4:0:0:9:2"),
            set(
                ExtraCursorShape::Block,
                vec![CursorTarget::Rect {
                    top: 0,
                    left: 0,
                    bottom: 9,
                    right: 2,
                }]
            )
        );
        assert_eq!(
            parsed(b">1;4:5:5:1:1"),
            set(
                ExtraCursorShape::Block,
                vec![CursorTarget::Rect {
                    top: 5,
                    left: 5,
                    bottom: 1,
                    right: 1,
                }]
            )
        );
    }

    #[test]
    fn unknown_coordinate_type_ignores_that_group_only() {
        assert_eq!(
            parsed(b">1;3:1:1;2:2:2"),
            set(ExtraCursorShape::Block, vec![point(2, 2)])
        );
        assert_eq!(
            parsed(b">1;2:2:2;9:1:1;1:1:1;2:3:3"),
            set(ExtraCursorShape::Block, vec![point(2, 2), point(3, 3)])
        );
    }

    #[test]
    fn empty_groups_are_ignored() {
        assert_eq!(
            parsed(b">1;;2:1:1;"),
            set(ExtraCursorShape::Block, vec![point(1, 1)])
        );
        assert_eq!(parsed(b">1;"), TerminalOutput::Skipped);
        assert_eq!(parsed(b">1;;"), TerminalOutput::Skipped);
        assert_eq!(parsed(b">1;:"), TerminalOutput::Skipped);
    }

    #[test]
    fn a_shape_with_no_group_does_nothing() {
        for params in [&b">1"[..], b">2", b">3", b">29", b">0"] {
            assert_eq!(parsed(params), TerminalOutput::Skipped, "{params:?}");
        }
    }

    #[test]
    fn a_shape_whose_groups_all_name_nothing_does_nothing() {
        assert_eq!(parsed(b">1;7:1:1"), TerminalOutput::Skipped);
        assert_eq!(parsed(b">1;3:1:1;5"), TerminalOutput::Skipped);
    }

    #[test]
    fn an_empty_which_is_clear() {
        assert_eq!(
            parsed(b">;4"),
            TerminalOutput::MultiCursor(MultiCursorCommand::SetShape {
                action: MultiCursorAction::Clear,
                targets: vec![CursorTarget::FullScreen],
            })
        );
    }

    #[test]
    fn an_unknown_which_with_groups_does_nothing() {
        for params in [&b">7;2:1:1"[..], b">4;2:1:1", b">28;2:1:1", b">99999;2:1:1"] {
            assert_eq!(parsed(params), TerminalOutput::Skipped, "{params:?}");
        }
    }

    // ── colours ─────────────────────────────────────────────────────────────

    #[test]
    fn srgb_colour() {
        assert_eq!(
            parsed(b">40;2:255:0:0"),
            color(
                ExtraCursorColorTarget::Cursor,
                ExtraCursorColor::Rgb(255, 0, 0)
            )
        );
    }

    #[test]
    fn indexed_colour_is_masked_to_8_bits() {
        assert_eq!(
            parsed(b">30;5:300"),
            color(ExtraCursorColorTarget::Text, ExtraCursorColor::Indexed(44))
        );
    }

    #[test]
    fn srgb_components_are_masked_to_8_bits() {
        assert_eq!(
            parsed(b">40;2:256:511:257"),
            color(
                ExtraCursorColorTarget::Cursor,
                ExtraCursorColor::Rgb(0, 255, 1)
            )
        );
    }

    #[test]
    fn special_and_unset_colours() {
        assert_eq!(
            parsed(b">40;1"),
            color(ExtraCursorColorTarget::Cursor, ExtraCursorColor::Special)
        );
        assert_eq!(
            parsed(b">30;0"),
            color(ExtraCursorColorTarget::Text, ExtraCursorColor::Unset)
        );
    }

    #[test]
    fn special_is_decided_by_the_colour_space_never_by_the_value() {
        // An sRGB or indexed colour whose numbers equal the special space's
        // code is an ordinary colour.
        assert_eq!(
            parsed(b">40;2:0:0:1"),
            color(
                ExtraCursorColorTarget::Cursor,
                ExtraCursorColor::Rgb(0, 0, 1)
            )
        );
        assert_eq!(
            parsed(b">40;5:1"),
            color(ExtraCursorColorTarget::Cursor, ExtraCursorColor::Indexed(1))
        );
    }

    #[test]
    fn empty_colour_values_are_zero_like_empty_coordinates() {
        assert_eq!(
            parsed(b">40;5:"),
            color(ExtraCursorColorTarget::Cursor, ExtraCursorColor::Indexed(0))
        );
        assert_eq!(
            parsed(b">30;2:::"),
            color(ExtraCursorColorTarget::Text, ExtraCursorColor::Rgb(0, 0, 0))
        );
    }

    #[test]
    fn incomplete_colour_group_does_nothing() {
        for params in [
            &b">40;2:1:2"[..],
            b">40;2",
            b">40;5",
            b">30;2:",
            b">30;:5:1",
        ] {
            assert_eq!(parsed(params), TerminalOutput::Skipped, "{params:?}");
        }
    }

    #[test]
    fn unknown_colour_space_does_nothing() {
        for params in [&b">40;9"[..], b">40;3:1:2:3", b">40;"] {
            assert_eq!(parsed(params), TerminalOutput::Skipped, "{params:?}");
        }
    }

    #[test]
    fn colour_without_a_group_does_nothing() {
        assert_eq!(parsed(b">30"), TerminalOutput::Skipped);
        assert_eq!(parsed(b">40"), TerminalOutput::Skipped);
    }

    #[test]
    fn the_last_valid_colour_group_wins() {
        assert_eq!(
            parsed(b">40;2:1:2:3;5:7"),
            color(ExtraCursorColorTarget::Cursor, ExtraCursorColor::Indexed(7))
        );
        // An invalid later group does not displace an earlier valid one.
        assert_eq!(
            parsed(b">40;5:7;9;2:1:2"),
            color(ExtraCursorColorTarget::Cursor, ExtraCursorColor::Indexed(7))
        );
    }

    #[test]
    fn colour_groups_ignore_values_past_those_the_space_needs() {
        assert_eq!(
            parsed(b">30;5:7:8:9:10"),
            color(ExtraCursorColorTarget::Text, ExtraCursorColor::Indexed(7))
        );
        assert_eq!(
            parsed(b">30;1:9:9:9:9:9"),
            color(ExtraCursorColorTarget::Text, ExtraCursorColor::Special)
        );
    }

    // ── malformed input ─────────────────────────────────────────────────────

    #[test]
    fn non_numeric_bytes_fail_the_whole_sequence() {
        for params in [
            &b">1;2:x:1"[..],
            b">x",
            b">1;2:1:1;a",
            b">7;2:x:1",
            b">100;x",
            b">40;2:1:x:3",
            b">1;2:-1:1",
            b">1;2:1.5:1",
            b">1;2:1:1<",
            b">1;2:1:1>",
        ] {
            let (outcome, output) = run(params);
            assert!(
                matches!(
                    outcome,
                    ParserOutcome::InvalidParserFailure(
                        ParserFailures::UnhandledMultiCursorCommand(_)
                    )
                ),
                "{params:?} gave {outcome:?}"
            );
            assert_eq!(output, [], "{params:?}");
        }
    }

    #[test]
    fn a_number_that_overflows_fails_the_whole_sequence() {
        let params = b">1;2:99999999999999999999999999:1";
        let (outcome, output) = run(params);
        assert!(matches!(outcome, ParserOutcome::InvalidParserFailure(_)));
        assert_eq!(output, []);
    }

    #[test]
    fn params_without_the_leading_prefix_are_invalid() {
        let (outcome, output) = run(b"1;2:1:1");
        assert!(matches!(outcome, ParserOutcome::InvalidParserFailure(_)));
        assert_eq!(output, []);
    }

    #[test]
    fn the_failure_text_is_bounded() {
        let mut params = b">1;2:x".to_vec();
        params.extend(std::iter::repeat_n(b'9', MAX_CSI_BYTES));
        let (outcome, _) = run(&params);
        let ParserOutcome::InvalidParserFailure(failure) = outcome else {
            panic!("expected a failure");
        };
        assert!(failure.to_string().len() < 2 * 1024);
    }

    // ── bounds ──────────────────────────────────────────────────────────────

    /// The parameter bytes of the longest body the CSI cap admits: the body
    /// also holds the space intermediate and the `q` final.
    const MAX_PARAM_BYTES: usize = MAX_CSI_BYTES - 2;

    fn target_count(output: &TerminalOutput) -> usize {
        let TerminalOutput::MultiCursor(MultiCursorCommand::SetShape { targets, .. }) = output
        else {
            panic!("expected a shape request, got {output:?}");
        };
        targets.len()
    }

    #[test]
    fn a_body_of_type_2_pairs_at_the_cap_stays_within_the_target_bound() {
        let mut params = b">1;2".to_vec();
        while params.len() + 4 <= MAX_PARAM_BYTES {
            params.extend_from_slice(b":1:1");
        }
        let count = target_count(&parsed(&params));
        assert_eq!(count, (MAX_PARAM_BYTES - 4) / 4);
        assert!(count <= MAX_MULTI_CURSOR_TARGETS / 2);
    }

    #[test]
    fn the_cheapest_possible_targets_reach_but_never_pass_the_bound() {
        // `0;` is the smallest target (two bytes): the densest packing there is.
        let mut params = b">1".to_vec();
        while params.len() + 2 <= MAX_PARAM_BYTES {
            params.extend_from_slice(b";0");
        }
        assert!(params.len() <= MAX_PARAM_BYTES);
        let count = target_count(&parsed(&params));
        assert!(count <= MAX_MULTI_CURSOR_TARGETS, "{count}");
        assert!(count >= MAX_MULTI_CURSOR_TARGETS - 2, "{count}");

        // The densest type-2 packing: pairs of empty numbers, two bytes each.
        let mut params = b">1;2".to_vec();
        while params.len() + 2 <= MAX_PARAM_BYTES {
            params.extend_from_slice(b"::");
        }
        let count = target_count(&parsed(&params));
        assert!(count <= MAX_MULTI_CURSOR_TARGETS, "{count}");
    }

    #[test]
    fn colour_groups_read_at_most_four_values_however_long_the_group() {
        let mut params = b">40;2:1:2:3".to_vec();
        while params.len() < MAX_PARAM_BYTES {
            params.extend_from_slice(b":9");
        }
        assert_eq!(
            parsed(&params),
            color(
                ExtraCursorColorTarget::Cursor,
                ExtraCursorColor::Rgb(1, 2, 3)
            )
        );
    }
}
