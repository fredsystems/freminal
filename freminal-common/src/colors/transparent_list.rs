// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Turning the configured `transparent_background_colors` list into slots.
//!
//! The option is a list of strings in kitty's `color@opacity` syntax. This
//! module resolves it to the [`TransparentBackgroundColors`] a pane starts
//! with, and reports every entry it had to skip, so a bad entry never stops the
//! rest of the configuration from loading.

use super::spec::{ColorSpecError, parse_color_spec_with_alpha};
use super::transparent::{
    TRANSPARENT_COLOR_COUNT, TransparentBackgroundColor, TransparentBackgroundColors,
    TransparentColorIndex,
};
use thiserror::Error;

/// Why part of a `transparent_background_colors` list was not used.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum TransparentColorIssue {
    /// An entry's colour could not be parsed; the entry is skipped.
    #[error("entry {entry:?} is not a valid colour ({error}); it is ignored")]
    InvalidColor {
        /// The entry as written.
        entry: String,
        /// Why its colour part did not parse.
        error: ColorSpecError,
    },
    /// The list held more distinct colours than there are slots; the extra
    /// entries are dropped.
    #[error(
        "at most {TRANSPARENT_COLOR_COUNT} transparent background colours are used; \
         {ignored} extra entries are ignored"
    )]
    TooMany {
        /// How many entries beyond the seventh were dropped.
        ignored: usize,
    },
}

/// The slots a configured list resolves to, and what was skipped on the way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTransparentColors {
    /// The resolved colours: the first entry fills slot 1, the next slot 2,
    /// and so on.
    pub colors: TransparentBackgroundColors,
    /// Every entry that was skipped or dropped, in list order.
    pub issues: Vec<TransparentColorIssue>,
}

/// Resolve a configured `transparent_background_colors` list.
///
/// Each entry is a colour with an optional `@opacity` suffix, parsed with
/// [`parse_color_spec_with_alpha`] (the grammar `OSC 21` uses); without an
/// opacity the colour follows the window opacity. Surrounding whitespace is
/// ignored.
///
/// An entry whose colour does not parse is skipped and reported. A colour
/// listed again replaces the earlier entry: the earlier one is dropped and the
/// later one keeps its own position. Only the first seven distinct colours are
/// used, and the rest are reported as [`TransparentColorIssue::TooMany`].
#[must_use]
pub fn resolve_transparent_background_colors(entries: &[String]) -> ResolvedTransparentColors {
    let mut issues = Vec::new();
    let mut parsed: Vec<TransparentBackgroundColor> = Vec::new();

    for entry in entries {
        match parse_color_spec_with_alpha(entry.trim()) {
            Ok((rgb, opacity)) => {
                parsed.retain(|earlier| earlier.rgb != rgb);
                parsed.push(TransparentBackgroundColor { rgb, opacity });
            }
            Err(error) => issues.push(TransparentColorIssue::InvalidColor {
                entry: entry.clone(),
                error,
            }),
        }
    }

    if parsed.len() > TRANSPARENT_COLOR_COUNT {
        issues.push(TransparentColorIssue::TooMany {
            ignored: parsed.len() - TRANSPARENT_COLOR_COUNT,
        });
    }

    let mut colors = TransparentBackgroundColors::empty();
    for (number, color) in (1_u8..).zip(parsed) {
        let Some(index) = TransparentColorIndex::new(number) else {
            break;
        };
        colors = colors.with(index, Some(color));
    }

    ResolvedTransparentColors { colors, issues }
}

/// Split the Settings text form of the list (entries separated by whitespace,
/// as in `kitty.conf`) into list entries.
#[must_use]
pub fn transparent_colors_from_text(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

/// Join list entries into the Settings text form, the inverse of
/// [`transparent_colors_from_text`].
#[must_use]
pub fn transparent_colors_to_text(entries: &[String]) -> String {
    entries.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::TransparentOpacity;

    fn list(entries: &[&str]) -> Vec<String> {
        entries.iter().map(|entry| (*entry).to_owned()).collect()
    }

    fn slot(resolved: &ResolvedTransparentColors, n: u8) -> Option<TransparentBackgroundColor> {
        resolved.colors.get(TransparentColorIndex::new(n).unwrap())
    }

    fn fixed(value: f64) -> TransparentOpacity {
        TransparentOpacity::from_clamped(value)
    }

    #[test]
    fn an_empty_list_resolves_to_no_colours() {
        let resolved = resolve_transparent_background_colors(&[]);
        assert!(resolved.colors.is_empty());
        assert_eq!(resolved.issues, Vec::new());
    }

    #[test]
    fn entries_fill_slots_in_list_order_with_their_opacities() {
        let resolved = resolve_transparent_background_colors(&list(&["red@0.5", "#00ff00@0.3"]));
        assert_eq!(resolved.issues, Vec::new());
        assert_eq!(
            slot(&resolved, 1),
            Some(TransparentBackgroundColor {
                rgb: (255, 0, 0),
                opacity: fixed(0.5),
            })
        );
        assert_eq!(
            slot(&resolved, 2),
            Some(TransparentBackgroundColor {
                rgb: (0, 255, 0),
                opacity: fixed(0.3),
            })
        );
        assert_eq!(slot(&resolved, 3), None);
    }

    #[test]
    fn an_entry_without_an_opacity_follows_the_window() {
        let resolved = resolve_transparent_background_colors(&list(&["blue"]));
        assert_eq!(
            slot(&resolved, 1),
            Some(TransparentBackgroundColor {
                rgb: (0, 0, 255),
                opacity: TransparentOpacity::Window,
            })
        );
    }

    #[test]
    fn surrounding_whitespace_in_an_entry_is_ignored() {
        let resolved = resolve_transparent_background_colors(&list(&["  red@0.5  "]));
        assert_eq!(resolved.issues, Vec::new());
        assert_eq!(
            slot(&resolved, 1),
            Some(TransparentBackgroundColor {
                rgb: (255, 0, 0),
                opacity: fixed(0.5),
            })
        );
    }

    #[test]
    fn a_repeated_colour_replaces_the_earlier_entry_and_keeps_its_own_position() {
        let resolved =
            resolve_transparent_background_colors(&list(&["red@0.1", "blue@0.2", "#ff0000@0.9"]));
        assert_eq!(resolved.issues, Vec::new());
        // The first red is dropped, so blue moves up and the later red follows it.
        assert_eq!(slot(&resolved, 1).map(|c| c.rgb), Some((0, 0, 255)));
        assert_eq!(
            slot(&resolved, 2),
            Some(TransparentBackgroundColor {
                rgb: (255, 0, 0),
                opacity: fixed(0.9),
            })
        );
        assert_eq!(slot(&resolved, 3), None);
    }

    #[test]
    fn more_than_seven_distinct_colours_keep_the_first_seven_and_report_the_rest() {
        let entries = list(&[
            "#000001", "#000002", "#000003", "#000004", "#000005", "#000006", "#000007", "#000008",
            "#000009",
        ]);
        let resolved = resolve_transparent_background_colors(&entries);
        assert_eq!(resolved.colors.iter().count(), 7);
        assert_eq!(slot(&resolved, 7).map(|c| c.rgb), Some((0, 0, 7)));
        assert_eq!(
            resolved.issues,
            vec![TransparentColorIssue::TooMany { ignored: 2 }]
        );
    }

    #[test]
    fn repeats_do_not_count_toward_the_limit() {
        let entries = list(&[
            "#000001", "#000002", "#000003", "#000004", "#000005", "#000006", "#000007", "#000001",
        ]);
        let resolved = resolve_transparent_background_colors(&entries);
        assert_eq!(resolved.issues, Vec::new());
        assert_eq!(resolved.colors.iter().count(), 7);
    }

    #[test]
    fn an_invalid_entry_is_skipped_and_reported_and_the_rest_still_load() {
        let resolved = resolve_transparent_background_colors(&list(&[
            "red@0.5",
            "notacolour@0.2",
            "@0.5",
            "blue",
        ]));
        assert_eq!(slot(&resolved, 1).map(|c| c.rgb), Some((255, 0, 0)));
        assert_eq!(slot(&resolved, 2).map(|c| c.rgb), Some((0, 0, 255)));
        assert_eq!(slot(&resolved, 3), None);
        assert_eq!(
            resolved.issues,
            vec![
                TransparentColorIssue::InvalidColor {
                    entry: "notacolour@0.2".to_owned(),
                    error: ColorSpecError::UnknownName,
                },
                TransparentColorIssue::InvalidColor {
                    entry: "@0.5".to_owned(),
                    error: ColorSpecError::Empty,
                },
            ]
        );
    }

    #[test]
    fn the_text_form_round_trips_a_space_separated_list() {
        let entries = transparent_colors_from_text("  red@0.5   #00ff00@0.3 ");
        assert_eq!(entries, list(&["red@0.5", "#00ff00@0.3"]));
        assert_eq!(
            transparent_colors_to_text(&entries),
            "red@0.5 #00ff00@0.3".to_owned()
        );
        assert_eq!(transparent_colors_from_text("   "), Vec::<String>::new());
    }
}
