// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What the tab bar shows for a pane's program-status records, and the text a
//! tooltip shows for them.
//!
//! Everything here is pure: it reads the records of one snapshot and the
//! user's acknowledgement and decides a badge, a tooltip, and what the
//! acknowledgement becomes. The tab bar draws from it and diffs it, and the
//! pane's input and tab-switch paths advance the acknowledgement.
//!
//! A record's `title`, `msg` and `app` are written by whatever program runs in
//! the terminal, so they are untrusted. [`sanitize_for_display`] removes the
//! characters that can make plain text read differently from how it is stored
//! (bidirectional overrides and every other invisible formatting character)
//! before any of them is shown. The text is only ever drawn as plain text,
//! never interpreted as markup.

use std::cmp::Ordering;

use freminal_common::buffer_states::program_status::{
    BlockedKind, ProgramStatusApp, Progress, ReportedState,
};
use freminal_terminal_emulator::snapshot::ProgramStatusEntry;

use crate::gui::icons::ChromeIcon;

/// The mark the tab bar draws for a pane's most urgent program-status record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramStatusBadge {
    /// A program is running.
    Working {
        /// How far along it is, when it said.
        progress: Progress,
    },
    /// A program cannot continue until the user does something.
    Blocked {
        /// What it is waiting for, when it said.
        kind: Option<BlockedKind>,
    },
    /// A program finished work the user has not yet seen.
    Done,
    /// A program failed and stopped, and the user has not yet seen it.
    Error,
}

impl ProgramStatusBadge {
    /// The badge a record asks for, or `None` for one that shows nothing.
    ///
    /// `idle` never shows. `done` and `error` show only while they are newer
    /// than `ack`; `working` and `blocked` are levels and always show.
    #[must_use]
    fn of(entry: &ProgramStatusEntry, ack: ProgramStatusAck) -> Option<Self> {
        match entry.state {
            ReportedState::Idle => None,
            ReportedState::Working { progress } => Some(Self::Working { progress }),
            ReportedState::Blocked { kind, .. } => Some(Self::Blocked { kind }),
            ReportedState::Done => ack.is_unseen(entry).then_some(Self::Done),
            ReportedState::Error => ack.is_unseen(entry).then_some(Self::Error),
        }
    }

    /// How urgent the badge is; larger is more urgent. The order is error,
    /// blocked, working, done.
    const fn urgency(self) -> u8 {
        match self {
            Self::Error => 4,
            Self::Blocked { .. } => 3,
            Self::Working { .. } => 2,
            Self::Done => 1,
        }
    }

    /// Whether this badge is strictly more urgent than `other`.
    #[must_use]
    pub const fn outranks(self, other: Self) -> bool {
        self.urgency() > other.urgency()
    }

    /// The icon the tab bar draws for this badge.
    #[must_use]
    pub const fn icon(self) -> ChromeIcon {
        match self {
            Self::Working { .. } => ChromeIcon::Hourglass,
            Self::Blocked { kind } => match kind {
                Some(BlockedKind::Question) => ChromeIcon::Question,
                Some(BlockedKind::Permission) => ChromeIcon::Shield,
                Some(BlockedKind::Auth) => ChromeIcon::Lock,
                None => ChromeIcon::Hand,
            },
            Self::Done => ChromeIcon::Check,
            Self::Error => ChromeIcon::Error,
        }
    }

    /// The short text drawn beside the icon: the percentage of a working
    /// program that reported one, nothing otherwise.
    #[must_use]
    pub fn caption(self) -> Option<String> {
        match self {
            Self::Working {
                progress: Progress::Percent(percent),
            } => Some(format!("{percent}%")),
            _ => None,
        }
    }
}

/// The newest record the user has seen, as that record's `updated` value.
///
/// `done` and `error` records stop showing once they are at or below it. A
/// record reported again gets a larger `updated`, so it shows again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ProgramStatusAck(u64);

impl ProgramStatusAck {
    /// Whether `entry` was reported after the user last saw this pane.
    const fn is_unseen(self, entry: &ProgramStatusEntry) -> bool {
        entry.updated > self.0
    }

    /// Mark every record in `entries` as seen. The acknowledgement only ever
    /// moves forward.
    pub fn acknowledge(&mut self, entries: &[ProgramStatusEntry]) {
        let newest = entries.iter().map(|entry| entry.updated).max();
        if let Some(newest) = newest {
            self.0 = self.0.max(newest);
        }
    }
}

/// The badge for the most urgent record in `entries`, with that record, or
/// `None` when nothing shows. Of equal urgency the most recently reported
/// record wins.
#[must_use]
pub fn badge_for(
    entries: &[ProgramStatusEntry],
    ack: ProgramStatusAck,
) -> Option<(ProgramStatusBadge, &ProgramStatusEntry)> {
    entries
        .iter()
        .filter_map(|entry| ProgramStatusBadge::of(entry, ack).map(|badge| (badge, entry)))
        .max_by_key(|(badge, entry)| (badge.urgency(), entry.updated))
}

/// The badge alone, for the tab bar's sample.
#[must_use]
pub fn shown_badge(
    entries: &[ProgramStatusEntry],
    ack: ProgramStatusAck,
) -> Option<ProgramStatusBadge> {
    badge_for(entries, ack).map(|(badge, _)| badge)
}

/// The tooltip for the badge `entries` shows under `ack`, or `None` when no
/// badge shows. Plain text, one fact per line, already sanitised.
#[cfg(test)]
#[must_use]
fn tooltip_for(entries: &[ProgramStatusEntry], ack: ProgramStatusAck) -> Option<String> {
    badge_for(entries, ack).map(|(badge, entry)| tooltip_text(entry, badge))
}

/// The inclusive ranges of Unicode general category `Cf` (format) in Unicode
/// 17.0, from `DerivedGeneralCategory.txt` (the file vendored under
/// `freminal-common/data/unicode-17/`). They include every bidirectional
/// control (U+061C, U+200E, U+200F, U+202A-U+202E, U+2066-U+2069), the
/// zero-width characters and the tag characters. Sorted, non-overlapping.
const FORMAT_CHARACTERS: &[(char, char)] = &[
    ('\u{00AD}', '\u{00AD}'),
    ('\u{0600}', '\u{0605}'),
    ('\u{061C}', '\u{061C}'),
    ('\u{06DD}', '\u{06DD}'),
    ('\u{070F}', '\u{070F}'),
    ('\u{0890}', '\u{0891}'),
    ('\u{08E2}', '\u{08E2}'),
    ('\u{180E}', '\u{180E}'),
    ('\u{200B}', '\u{200F}'),
    ('\u{202A}', '\u{202E}'),
    ('\u{2060}', '\u{2064}'),
    ('\u{2066}', '\u{206F}'),
    ('\u{FEFF}', '\u{FEFF}'),
    ('\u{FFF9}', '\u{FFFB}'),
    ('\u{110BD}', '\u{110BD}'),
    ('\u{110CD}', '\u{110CD}'),
    ('\u{13430}', '\u{1343F}'),
    ('\u{1BCA0}', '\u{1BCA3}'),
    ('\u{1D173}', '\u{1D17A}'),
    ('\u{E0001}', '\u{E0001}'),
    ('\u{E0020}', '\u{E007F}'),
];

/// Characters outside general category `Cf` that are removed as well, because
/// they draw as nothing or break the single-line text a tooltip line is:
///
/// - U+2028 LINE SEPARATOR and U+2029 PARAGRAPH SEPARATOR (`Zl`, `Zp`) start a
///   new line, and U+2029 is a bidirectional paragraph break.
/// - U+115F HANGUL CHOSEONG FILLER, U+1160 HANGUL JUNGSEONG FILLER, U+3164
///   HANGUL FILLER and U+FFA0 HALFWIDTH HANGUL FILLER (`Lo`) are invisible
///   letters, which let text pose as empty or as something it is not.
const OTHER_INVISIBLE_CHARACTERS: &[char] = &[
    '\u{115F}', '\u{1160}', '\u{2028}', '\u{2029}', '\u{3164}', '\u{FFA0}',
];

/// Whether `c` is removed from displayed program text: a control character
/// (which the parser already refuses, so this is defensive), a format
/// character or one of [`OTHER_INVISIBLE_CHARACTERS`].
pub(super) fn is_removed(c: char) -> bool {
    c.is_control()
        || OTHER_INVISIBLE_CHARACTERS.contains(&c)
        || FORMAT_CHARACTERS
            .binary_search_by(|&(low, high)| {
                if high < c {
                    Ordering::Less
                } else if low > c {
                    Ordering::Greater
                } else {
                    Ordering::Equal
                }
            })
            .is_ok()
}

/// `text` with every control character and every invisible formatting
/// character removed, so that what is shown is what is stored. Everything
/// else, including combining marks, emoji and their joiners' neighbours, is
/// kept.
#[must_use]
pub fn sanitize_for_display(text: &str) -> String {
    text.chars().filter(|c| !is_removed(*c)).collect()
}

/// The first line of a tooltip: the state, with what a blocked program waits
/// for or how far a working one is.
fn state_line(badge: ProgramStatusBadge) -> String {
    match badge {
        ProgramStatusBadge::Working {
            progress: Progress::Percent(percent),
        } => format!("Working {percent}%"),
        ProgramStatusBadge::Working {
            progress: Progress::Indeterminate,
        } => "Working".to_owned(),
        ProgramStatusBadge::Blocked { kind } => match kind {
            Some(BlockedKind::Permission) => "Blocked: permission".to_owned(),
            Some(BlockedKind::Question) => "Blocked: question".to_owned(),
            Some(BlockedKind::Auth) => "Blocked: authentication".to_owned(),
            None => "Blocked".to_owned(),
        },
        ProgramStatusBadge::Done => "Done".to_owned(),
        ProgramStatusBadge::Error => "Error".to_owned(),
    }
}

/// The tooltip text for `entry` shown as `badge`: the state, then the app,
/// title and message that are present, each sanitised, one per line. A field
/// that is empty once sanitised is left out.
#[must_use]
pub fn tooltip_text(entry: &ProgramStatusEntry, badge: ProgramStatusBadge) -> String {
    let mut lines = vec![state_line(badge)];
    let app = entry.app.as_ref().map(ProgramStatusApp::as_str);
    for field in [app, entry.title.as_deref(), entry.msg.as_deref()]
        .into_iter()
        .flatten()
    {
        let clean = sanitize_for_display(field);
        if !clean.is_empty() {
            lines.push(clean);
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use freminal_common::buffer_states::program_status::ProgramStatusId;

    use super::*;

    fn entry(state: ReportedState, updated: u64) -> ProgramStatusEntry {
        ProgramStatusEntry {
            id: None,
            state,
            app: None,
            title: None,
            msg: None,
            updated,
        }
    }

    const WORKING: ReportedState = ReportedState::Working {
        progress: Progress::Indeterminate,
    };
    const BLOCKED: ReportedState = ReportedState::Blocked {
        kind: None,
        progress: Progress::Indeterminate,
    };

    fn badge(entries: &[ProgramStatusEntry], ack: ProgramStatusAck) -> Option<ProgramStatusBadge> {
        shown_badge(entries, ack)
    }

    #[test]
    fn each_state_alone_picks_its_badge() {
        let none = ProgramStatusAck::default();
        assert_eq!(badge(&[], none), None);
        assert_eq!(badge(&[entry(ReportedState::Idle, 1)], none), None);
        assert_eq!(
            badge(&[entry(WORKING, 1)], none),
            Some(ProgramStatusBadge::Working {
                progress: Progress::Indeterminate
            })
        );
        assert_eq!(
            badge(&[entry(BLOCKED, 1)], none),
            Some(ProgramStatusBadge::Blocked { kind: None })
        );
        assert_eq!(
            badge(&[entry(ReportedState::Done, 1)], none),
            Some(ProgramStatusBadge::Done)
        );
        assert_eq!(
            badge(&[entry(ReportedState::Error, 1)], none),
            Some(ProgramStatusBadge::Error)
        );
    }

    #[test]
    fn the_most_urgent_state_wins() {
        let none = ProgramStatusAck::default();
        let all = [
            entry(ReportedState::Idle, 1),
            entry(ReportedState::Done, 2),
            entry(WORKING, 3),
            entry(BLOCKED, 4),
            entry(ReportedState::Error, 5),
        ];
        assert_eq!(badge(&all, none), Some(ProgramStatusBadge::Error));
        assert_eq!(
            badge(&all[..4], none),
            Some(ProgramStatusBadge::Blocked { kind: None })
        );
        assert!(matches!(
            badge(&all[..3], none),
            Some(ProgramStatusBadge::Working { .. })
        ));
        assert_eq!(badge(&all[..2], none), Some(ProgramStatusBadge::Done));
        // The order does not depend on where in the list a record sits.
        let reversed: Vec<_> = all.iter().rev().cloned().collect();
        assert_eq!(badge(&reversed, none), Some(ProgramStatusBadge::Error));
    }

    #[test]
    fn within_one_state_the_latest_report_wins() {
        let none = ProgramStatusAck::default();
        let older = entry(
            ReportedState::Working {
                progress: Progress::Percent(10),
            },
            1,
        );
        let newer = entry(
            ReportedState::Working {
                progress: Progress::Percent(70),
            },
            2,
        );
        let expected = Some(ProgramStatusBadge::Working {
            progress: Progress::Percent(70),
        });
        assert_eq!(badge(&[older.clone(), newer.clone()], none), expected);
        assert_eq!(badge(&[newer, older], none), expected);
    }

    #[test]
    fn working_and_blocked_carry_what_the_record_said() {
        let none = ProgramStatusAck::default();
        let blocked = entry(
            ReportedState::Blocked {
                kind: Some(BlockedKind::Auth),
                progress: Progress::Percent(5),
            },
            1,
        );
        assert_eq!(
            badge(&[blocked], none),
            Some(ProgramStatusBadge::Blocked {
                kind: Some(BlockedKind::Auth)
            })
        );
    }

    #[test]
    fn done_and_error_hide_once_acknowledged_but_working_and_blocked_do_not() {
        let entries = [
            entry(ReportedState::Done, 1),
            entry(ReportedState::Error, 2),
            entry(WORKING, 3),
        ];
        let mut ack = ProgramStatusAck::default();
        ack.acknowledge(&entries);
        // Only the level state is left.
        assert!(matches!(
            badge(&entries, ack),
            Some(ProgramStatusBadge::Working { .. })
        ));
        assert_eq!(badge(&[entry(ReportedState::Done, 1)], ack), None);
        assert_eq!(badge(&[entry(ReportedState::Error, 2)], ack), None);
        assert_eq!(
            badge(&[entry(BLOCKED, 3)], ack),
            Some(ProgramStatusBadge::Blocked { kind: None })
        );
    }

    #[test]
    fn a_re_report_after_the_acknowledgement_shows_again() {
        let mut ack = ProgramStatusAck::default();
        ack.acknowledge(&[entry(ReportedState::Error, 4)]);
        assert_eq!(badge(&[entry(ReportedState::Error, 4)], ack), None);
        // The same content reported again carries a later `updated`.
        assert_eq!(
            badge(&[entry(ReportedState::Error, 5)], ack),
            Some(ProgramStatusBadge::Error)
        );
    }

    #[test]
    fn the_acknowledgement_never_moves_backwards() {
        let mut ack = ProgramStatusAck::default();
        ack.acknowledge(&[entry(ReportedState::Done, 9)]);
        ack.acknowledge(&[entry(ReportedState::Done, 3)]);
        ack.acknowledge(&[]);
        assert_eq!(badge(&[entry(ReportedState::Done, 9)], ack), None);
    }

    #[test]
    fn the_icons_and_captions_follow_the_badge() {
        let working = ProgramStatusBadge::Working {
            progress: Progress::Percent(40),
        };
        assert_eq!(working.icon(), ChromeIcon::Hourglass);
        assert_eq!(working.caption().as_deref(), Some("40%"));
        let indeterminate = ProgramStatusBadge::Working {
            progress: Progress::Indeterminate,
        };
        assert_eq!(indeterminate.caption(), None);
        assert_eq!(
            ProgramStatusBadge::Blocked { kind: None }.icon(),
            ChromeIcon::Hand
        );
        for (kind, icon) in [
            (Some(BlockedKind::Question), ChromeIcon::Question),
            (Some(BlockedKind::Permission), ChromeIcon::Shield),
            (Some(BlockedKind::Auth), ChromeIcon::Lock),
        ] {
            assert_eq!(ProgramStatusBadge::Blocked { kind }.icon(), icon);
        }
        assert_eq!(ProgramStatusBadge::Done.icon(), ChromeIcon::Check);
        assert_eq!(ProgramStatusBadge::Error.icon(), ChromeIcon::Error);
        assert_eq!(ProgramStatusBadge::Done.caption(), None);
    }

    #[test]
    fn every_format_and_bidi_character_is_removed() {
        let removed = [
            '\u{00AD}',
            '\u{0600}',
            '\u{0605}',
            '\u{061C}',
            '\u{06DD}',
            '\u{070F}',
            '\u{0890}',
            '\u{0891}',
            '\u{08E2}',
            '\u{180E}',
            '\u{200B}',
            '\u{200C}',
            '\u{200D}',
            '\u{200E}',
            '\u{200F}',
            '\u{202A}',
            '\u{202B}',
            '\u{202C}',
            '\u{202D}',
            '\u{202E}',
            '\u{2060}',
            '\u{2064}',
            '\u{2066}',
            '\u{2067}',
            '\u{2068}',
            '\u{2069}',
            '\u{206A}',
            '\u{206F}',
            '\u{FEFF}',
            '\u{FFF9}',
            '\u{FFFB}',
            '\u{110BD}',
            '\u{110CD}',
            '\u{13430}',
            '\u{1343F}',
            '\u{1BCA0}',
            '\u{1BCA3}',
            '\u{1D173}',
            '\u{1D17A}',
            '\u{E0001}',
            '\u{E0020}',
            '\u{E0041}',
            '\u{E007F}',
        ];
        for c in removed {
            let text = format!("a{c}b");
            assert_eq!(sanitize_for_display(&text), "ab", "U+{:04X}", u32::from(c));
        }
    }

    #[test]
    fn line_and_paragraph_separators_and_hangul_fillers_are_removed() {
        for c in [
            '\u{2028}', '\u{2029}', '\u{115F}', '\u{1160}', '\u{3164}', '\u{FFA0}',
        ] {
            assert_eq!(
                sanitize_for_display(&format!("a{c}b")),
                "ab",
                "U+{:04X}",
                u32::from(c)
            );
        }
        // Letters beside the fillers are kept.
        assert_eq!(
            sanitize_for_display("\u{1161}\u{3163}\u{FFA1}"),
            "\u{1161}\u{3163}\u{FFA1}"
        );
        // Text made only of a filler is empty, so the tooltip leaves it out.
        let mut spoof = entry(ReportedState::Done, 1);
        spoof.title = Some("\u{3164}".to_owned());
        assert_eq!(tooltip_text(&spoof, ProgramStatusBadge::Done), "Done");
    }

    #[test]
    fn control_characters_are_removed_defensively() {
        assert_eq!(
            sanitize_for_display("a\u{0}b\u{7}c\u{1b}d\u{7f}e\u{85}f\n"),
            "abcdef"
        );
    }

    #[test]
    fn ordinary_text_is_unchanged() {
        for text in [
            "",
            "build finished in 12.5s",
            "héllo wörld",
            "日本語のテキスト",
            "e\u{301} combining mark",
            "emoji \u{1F600} and \u{1F468}\u{1F3FD} skin tone",
            "<b>not markup</b> & [link](x)",
        ] {
            assert_eq!(sanitize_for_display(text), text);
        }
    }

    #[test]
    fn characters_next_to_a_format_range_are_kept() {
        // One below and one above the edges of ranges in the table.
        for c in [
            '\u{00AC}', '\u{00AE}', '\u{200A}', '\u{2010}', '\u{2065}', '\u{2070}',
        ] {
            assert_eq!(sanitize_for_display(&c.to_string()), c.to_string());
        }
    }

    #[test]
    fn a_bidi_override_cannot_reorder_the_shown_text() {
        // "evil" followed by a right-to-left override and "exe.txt" would draw
        // as "evil" + reversed text; with the override gone it draws as written.
        assert_eq!(sanitize_for_display("evil\u{202E}txt.exe"), "eviltxt.exe");
    }

    #[test]
    fn the_tooltip_names_the_state_then_the_fields_that_are_present() {
        let mut full = entry(
            ReportedState::Working {
                progress: Progress::Percent(40),
            },
            1,
        );
        full.app = ProgramStatusApp::parse(b"claude");
        full.title = Some("Refactor".to_owned());
        full.msg = Some("Running the tests".to_owned());
        let working = ProgramStatusBadge::Working {
            progress: Progress::Percent(40),
        };
        assert_eq!(
            tooltip_text(&full, working),
            "Working 40%\nclaude\nRefactor\nRunning the tests"
        );

        let bare = entry(ReportedState::Done, 2);
        assert_eq!(tooltip_text(&bare, ProgramStatusBadge::Done), "Done");
        assert_eq!(tooltip_text(&bare, ProgramStatusBadge::Error), "Error",);
    }

    #[test]
    fn the_blocked_line_names_what_is_awaited() {
        let e = entry(BLOCKED, 1);
        for (kind, line) in [
            (None, "Blocked"),
            (Some(BlockedKind::Permission), "Blocked: permission"),
            (Some(BlockedKind::Question), "Blocked: question"),
            (Some(BlockedKind::Auth), "Blocked: authentication"),
        ] {
            assert_eq!(tooltip_text(&e, ProgramStatusBadge::Blocked { kind }), line);
        }
        assert_eq!(
            tooltip_text(
                &e,
                ProgramStatusBadge::Working {
                    progress: Progress::Indeterminate
                }
            ),
            "Working"
        );
    }

    #[test]
    fn the_tooltip_never_contains_a_removed_character() {
        let mut hostile = entry(ReportedState::Error, 1);
        hostile.title = Some("ti\u{202E}tle\u{200B}".to_owned());
        hostile.msg = Some("\u{2066}m\u{FEFF}sg\u{E0041}\u{0007}".to_owned());
        let text = tooltip_text(&hostile, ProgramStatusBadge::Error);
        assert_eq!(text, "Error\ntitle\nmsg");
        // The newline separating the lines is the only control character.
        assert!(text.chars().all(|c| c == '\n' || !is_removed(c)));
    }

    #[test]
    fn a_field_that_is_empty_once_sanitised_is_left_out() {
        let mut hidden = entry(ReportedState::Done, 1);
        hidden.title = Some("\u{200B}\u{200B}".to_owned());
        hidden.msg = Some("done".to_owned());
        assert_eq!(
            tooltip_text(&hidden, ProgramStatusBadge::Done),
            "Done\ndone"
        );
    }

    #[test]
    fn the_tooltip_follows_the_shown_record_and_the_acknowledgement() {
        let mut working = entry(WORKING, 1);
        working.msg = Some("building".to_owned());
        let mut errored = entry(ReportedState::Error, 2);
        errored.msg = Some("it broke".to_owned());
        let entries = [working, errored];
        let none = ProgramStatusAck::default();
        assert_eq!(
            tooltip_for(&entries, none).as_deref(),
            Some("Error\nit broke")
        );
        let mut ack = none;
        ack.acknowledge(&entries);
        assert_eq!(
            tooltip_for(&entries, ack).as_deref(),
            Some("Working\nbuilding")
        );
        assert_eq!(tooltip_for(&[], ack), None);
    }

    #[test]
    fn a_child_record_can_be_the_one_shown() {
        let mut child = entry(ReportedState::Error, 3);
        child.id = ProgramStatusId::parse(b"job/1");
        let root = entry(WORKING, 4);
        assert_eq!(
            badge(&[root, child], ProgramStatusAck::default()),
            Some(ProgramStatusBadge::Error)
        );
    }
}
