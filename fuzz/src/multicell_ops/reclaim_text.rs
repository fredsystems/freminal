// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The reclaim oracle's readers: the whole text of a buffer, both screens,
//! and the comparison of two such readings.
//!
//! A sweep of the cluster table must change no cell's text. To see that, the
//! text has to be read once from the state just before the sweep and once
//! from the state just after it, including the rows packed into compressed
//! blocks and the screen that is not showing. The public readers that reach
//! those rows decompress them, which would disturb the storage state the run
//! is fuzzing, so the driver reads two disposable replays of the same
//! operations instead (see `Session::check_reclaim`) and this module reads
//! what they hold.

use freminal_buffer::buffer::Buffer;
use freminal_common::buffer_states::{buffer_type::BufferType, tchar::TChar};

use super::oracles::OracleFailure;

/// Everything one screen holds: the scrollback rows, then the screen's rows,
/// flattened, one entry per character (a newline between rows).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenRead {
    /// Which screen this is.
    pub screen: BufferType,
    /// The characters, as the flatten produces them: a cluster is its id.
    pub chars: Vec<TChar>,
    /// The text of each of `chars`, resolved through the table that was
    /// current when it was read. An id that no longer resolves reads as
    /// U+FFFD, which differs from the text it had.
    pub text: Vec<Vec<u8>>,
}

/// Decompress every packed row of the active screen, through the reads a
/// search and a frame make. Both only unpack and fill caches: no cell, mark or
/// join changes. The alternate screen has no packed rows.
pub fn unpack_active(buffer: &mut Buffer) {
    let _ = buffer.scrollback_as_tchars_tags_widths(0);
    let _ = buffer.visible_as_tchars_and_tags_extended_arc(0, 0);
}

/// The text of the active screen: scrollback (decompressing it) and screen.
fn read_active(buffer: &mut Buffer) -> ScreenRead {
    let (mut chars, _, _, _, _) = buffer.scrollback_as_tchars_tags_widths(0);
    let (visible, _, _, _, _) = buffer.visible_as_tchars_and_tags_extended_arc(0, 0);
    chars.extend(visible.iter().copied());
    let table = buffer.clusters();
    let text = chars
        .iter()
        .map(|ch| ch.as_bytes_with(table).to_vec())
        .collect();
    ScreenRead {
        screen: buffer.kind(),
        chars,
        text,
    }
}

/// Read both screens of `buffer`: the one showing, then the other, which is
/// switched to. The buffer is a disposable replay, so the switch is free to
/// restructure it.
pub fn read_both_screens(buffer: &mut Buffer) -> [ScreenRead; 2] {
    let showing = read_active(buffer);
    match showing.screen {
        BufferType::Primary => buffer.switch_to_alternate(),
        BufferType::Alternate => buffer.switch_to_primary(),
    }
    [showing, read_active(buffer)]
}

/// The first place two readings of the same buffer differ, as the screen and
/// the index of the first character that differs (or that one reading has and
/// the other lacks).
#[must_use]
pub fn first_text_difference(
    before: &[ScreenRead; 2],
    after: &[ScreenRead; 2],
) -> Option<OracleFailure> {
    for (was, now) in before.iter().zip(after) {
        if was.screen != now.screen {
            return Some(OracleFailure::ReclaimChangedText {
                screen: now.screen,
                first_difference: 0,
            });
        }
        if was.text != now.text {
            let first_difference = was
                .text
                .iter()
                .zip(&now.text)
                .position(|(a, b)| a != b)
                .unwrap_or_else(|| was.text.len().min(now.text.len()));
            return Some(OracleFailure::ReclaimChangedText {
                screen: now.screen,
                first_difference,
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(screen: BufferType, text: &[&str]) -> ScreenRead {
        ScreenRead {
            screen,
            chars: Vec::new(),
            text: text.iter().map(|t| t.as_bytes().to_vec()).collect(),
        }
    }

    fn both(primary: &[&str], alternate: &[&str]) -> [ScreenRead; 2] {
        [
            read(BufferType::Primary, primary),
            read(BufferType::Alternate, alternate),
        ]
    }

    #[test]
    fn equal_readings_have_no_difference() {
        let a = both(&["a", "b"], &["c"]);
        assert_eq!(first_text_difference(&a, &a.clone()), None);
    }

    #[test]
    fn a_changed_character_names_its_screen_and_index() {
        let before = both(&["a", "b", "c"], &["x"]);
        let after = both(&["a", "b", "c"], &["\u{fffd}"]);
        assert_eq!(
            first_text_difference(&before, &after),
            Some(OracleFailure::ReclaimChangedText {
                screen: BufferType::Alternate,
                first_difference: 0
            })
        );
        let after = both(&["a", "\u{fffd}", "c"], &["x"]);
        assert_eq!(
            first_text_difference(&before, &after),
            Some(OracleFailure::ReclaimChangedText {
                screen: BufferType::Primary,
                first_difference: 1
            })
        );
    }

    #[test]
    fn a_reading_that_lost_or_gained_characters_differs_where_it_ends() {
        let before = both(&["a", "b"], &[]);
        let after = both(&["a"], &[]);
        assert_eq!(
            first_text_difference(&before, &after),
            Some(OracleFailure::ReclaimChangedText {
                screen: BufferType::Primary,
                first_difference: 1
            })
        );
    }

    #[test]
    fn reading_a_fresh_buffer_reads_both_screens() {
        let mut buffer = Buffer::new(4, 2);
        let [first, second] = read_both_screens(&mut buffer);
        assert_eq!(first.screen, BufferType::Primary);
        assert_eq!(second.screen, BufferType::Alternate);
    }
}
