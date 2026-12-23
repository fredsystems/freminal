// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Breaking the spellings of a needle in raw fuzzer bytes, as a log renders them.
//!
//! The parser's "invalid sequence" trace echoes the bytes it could not parse
//! through `escape_sequence_for_log`: printable ASCII verbatim (a backslash and
//! a double quote escaped), every other byte as `\xNN`. A needle can therefore
//! be spelled by the rendering without being spelled by the raw bytes: a
//! control byte's hex digits can start a hex spelling that the raw bytes go on
//! to finish. So the bytes are judged as the log shows them.

use freminal_terminal_emulator::ansi_components::tracer::escape_sequence_for_log;

/// The fewest characters of a needle that may be completed by what precedes the
/// raw feed in the trace.
const MIN_ANCHORED_LEN: usize = 4;

/// The most leading characters of a needle the trace can supply before the raw
/// feed: an escape's digits, or the `1bc` of an `ESC c`.
const MAX_SUPPLIED_PREFIX: usize = 3;

/// Bytes tried first as the replacement, then every printable byte.
const PREFERRED_FILLERS: [u8; 4] = *b"~`|^";

/// Replace bytes of `bytes` until no needle appears in the rendering the log
/// makes of them, and return the result (the same length).
///
/// The rendering is scanned left to right. While a needle matches at a position,
/// one verbatim-rendered raw byte inside the match is replaced by a printable
/// byte that occurs in no needle and is neither `\` nor `"`. That byte renders
/// as itself and cannot be part of any match, so a replacement removes the
/// match and creates none, and no byte is replaced twice: the loop ends after
/// at most one replacement per byte. A needle that could match without a
/// verbatim byte would have to fit inside one `\xNN` escape; every needle is
/// longer than that, so a match always holds a verbatim byte.
///
/// A needle is also broken where it starts the rendering with one to
/// [`MAX_SUPPLIED_PREFIX`] of its leading characters missing (at least
/// [`MIN_ANCHORED_LEN`] kept): the trace can supply those characters itself.
///
/// Empty needles are ignored.
#[must_use]
pub fn break_rendered_spellings(mut bytes: Vec<u8>, needles: &[&str]) -> Vec<u8> {
    let needles: Vec<&[u8]> = needles
        .iter()
        .map(|needle| needle.as_bytes())
        .filter(|needle| !needle.is_empty())
        .collect();
    let Some(filler) = filler_byte(&needles) else {
        return bytes;
    };
    let mut anchored: Vec<&[u8]> = needles.clone();
    for needle in &needles {
        for dropped in 1..=MAX_SUPPLIED_PREFIX {
            if let Some(suffix) = needle.get(dropped..)
                && suffix.len() >= MIN_ANCHORED_LEN
            {
                anchored.push(suffix);
            }
        }
    }

    // The rendering, and for every rendered byte the raw byte it is, when that
    // raw byte renders as itself.
    let mut rendered: Vec<u8> = Vec::new();
    let mut owner: Vec<Option<usize>> = Vec::new();
    for (index, byte) in bytes.iter().enumerate() {
        let text = escape_sequence_for_log(&[*byte]);
        let verbatim = text.len() == 1;
        for shown in text.bytes() {
            rendered.push(shown);
            owner.push(verbatim.then_some(index));
        }
    }

    for start in 0..rendered.len() {
        let wanted = if start == 0 { &anchored } else { &needles };
        while let Some(end) = match_end(&rendered, start, wanted) {
            let Some((at, raw)) = (start..end)
                .rev()
                .find_map(|at| owner.get(at).copied().flatten().map(|raw| (at, raw)))
            else {
                break;
            };
            if let Some(shown) = rendered.get_mut(at) {
                *shown = filler;
            }
            if let Some(byte) = bytes.get_mut(raw) {
                *byte = filler;
            }
        }
    }
    bytes
}

/// Where the first listed needle that matches `rendered` at `start` ends.
fn match_end(rendered: &[u8], start: usize, needles: &[&[u8]]) -> Option<usize> {
    let tail = rendered.get(start..)?;
    needles
        .iter()
        .find(|needle| tail.starts_with(needle))
        .map(|needle| start + needle.len())
}

/// A printable byte, not `\` or `"`, that no needle holds.
fn filler_byte(needles: &[&[u8]]) -> Option<u8> {
    PREFERRED_FILLERS
        .into_iter()
        .chain(0x20..=0x7e)
        .find(|byte| *byte != b'\\' && *byte != b'"' && needles.iter().all(|n| !n.contains(byte)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(bytes: &[u8]) -> String {
        escape_sequence_for_log(bytes)
    }

    #[test]
    fn a_needle_the_rendering_spells_from_an_escape_digit_is_broken() {
        // `\x14` renders as `\x14`; its `4` and the verbatim `6555` spell `46555`.
        let raw = b"\x146555a".to_vec();
        let broken = break_rendered_spellings(raw.clone(), &["46555a"]);
        assert_eq!(broken.len(), raw.len());
        assert!(!shown(&broken).contains("46555a"));
        assert_eq!(broken.first(), Some(&0x14), "the control byte is kept");
    }

    #[test]
    fn clean_bytes_and_empty_needles_are_left_alone() {
        let raw = b"nothing \x01 here".to_vec();
        assert_eq!(break_rendered_spellings(raw.clone(), &["abcd", ""]), raw);
        assert_eq!(break_rendered_spellings(raw.clone(), &[]), raw);
    }

    #[test]
    fn the_filler_is_in_no_needle() {
        let broken = break_rendered_spellings(b"~~~~".to_vec(), &["~~~~", "`|"]);
        assert!(!shown(&broken).contains("~~~~"));
        assert_eq!(broken.iter().copied().filter(|b| *b == b'^').count(), 1);
    }

    #[test]
    fn a_needle_missing_its_first_characters_is_broken_only_at_the_start() {
        let at_start = break_rendered_spellings(b"cdefgh".to_vec(), &["abcdefgh"]);
        assert_ne!(at_start, b"cdefgh");
        let later = b"x cdefgh".to_vec();
        assert_eq!(
            break_rendered_spellings(later.clone(), &["abcdefgh"]),
            later
        );
        // Four characters must stay: three is not enough to be a spelling.
        let short = b"fgh".to_vec();
        assert_eq!(
            break_rendered_spellings(short.clone(), &["abcdefgh"]),
            short
        );
    }
}
