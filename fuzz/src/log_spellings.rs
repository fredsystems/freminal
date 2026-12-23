// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Breaking the spellings of a needle in raw fuzzer bytes, in every shape the
//! terminal shows them in.
//!
//! The terminal repeats raw bytes it was fed, changed on the way, in three
//! places a payload oracle reads:
//!
//! - the parser's "invalid sequence" trace echoes them through
//!   `escape_sequence_for_log`: printable ASCII verbatim (a backslash and a
//!   double quote escaped), every other byte as `\xNN`. A control byte's hex
//!   digits can start a spelling the raw bytes go on to finish;
//! - a string body (an OSC title, a notification) is stored with its C0 bytes
//!   and DEL dropped, so a needle with control bytes spread through it reads as
//!   the needle in the command that carries it;
//! - an XTGETTCAP name is hex-decoded (either case, per digit) before it is
//!   logged, so the hex encoding of a needle logs as the needle.
//!
//! Each shape is judged on its own and broken where a needle appears.

use freminal_terminal_emulator::ansi_components::tracer::escape_sequence_for_log;

/// The fewest characters of a needle that may be completed by what precedes the
/// raw feed in the trace.
const MIN_ANCHORED_LEN: usize = 4;

/// The most leading characters of a needle the trace can supply before the raw
/// feed. The trace is not cleared between feeds, so what the previous operation
/// left can end in an escape's digits, the `x1bc` of RIS, or a mode set such as
/// `5522h` or `5522l`.
const MAX_SUPPLIED_PREFIX: usize = 5;

/// Bytes tried first as the replacement, then every printable byte.
const PREFERRED_FILLERS: [u8; 4] = *b"~`|^";

/// Whether a needle matches letters of either case.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Case {
    Exact,
    Insensitive,
}

struct Needle {
    text: Vec<u8>,
    case: Case,
}

impl Needle {
    fn exact(text: &[u8]) -> Self {
        Self {
            text: text.to_vec(),
            case: Case::Exact,
        }
    }

    /// The lowercase hex encoding of `text`, matched in either case: the
    /// parser's hex decoder accepts both, digit by digit.
    fn hex_of(text: &[u8]) -> Self {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let digits = text
            .iter()
            .flat_map(|byte| [byte >> 4, byte & 0x0f])
            .filter_map(|nibble| DIGITS.get(usize::from(nibble)).copied())
            .collect();
        Self {
            text: digits,
            case: Case::Insensitive,
        }
    }

    fn end_at(&self, haystack: &[u8], start: usize) -> Option<usize> {
        let window = haystack.get(start..)?.get(..self.text.len())?;
        let same = match self.case {
            Case::Exact => window == self.text.as_slice(),
            Case::Insensitive => window.eq_ignore_ascii_case(&self.text),
        };
        same.then_some(start + self.text.len())
    }
}

/// Bytes as one shape shows them, and for each the raw byte it stands for when
/// that byte may be replaced without changing the shape's length.
struct Shape {
    shown: Vec<u8>,
    owner: Vec<Option<usize>>,
}

impl Shape {
    /// The log trace's rendering: only a byte that renders as itself is
    /// replaceable.
    fn rendering(bytes: &[u8]) -> Self {
        let mut shape = Self {
            shown: Vec::new(),
            owner: Vec::new(),
        };
        for (index, byte) in bytes.iter().enumerate() {
            let text = escape_sequence_for_log(&[*byte]);
            let verbatim = text.len() == 1;
            for shown in text.bytes() {
                shape.shown.push(shown);
                shape.owner.push(verbatim.then_some(index));
            }
        }
        shape
    }

    /// The bytes with every C0 byte and DEL removed.
    fn without_controls(bytes: &[u8]) -> Self {
        let mut shape = Self {
            shown: Vec::new(),
            owner: Vec::new(),
        };
        for (index, byte) in bytes.iter().enumerate() {
            if *byte >= 0x20 && *byte != 0x7f {
                shape.shown.push(*byte);
                shape.owner.push(Some(index));
            }
        }
        shape
    }

    /// The bytes as they are.
    fn raw(bytes: &[u8]) -> Self {
        Self {
            shown: bytes.to_vec(),
            owner: (0..bytes.len()).map(Some).collect(),
        }
    }

    /// Replace one raw byte of every match with `filler`. `at_start` is tried
    /// instead of `anywhere` at the first position.
    fn break_matches(
        &self,
        bytes: &mut [u8],
        anywhere: &[&Needle],
        at_start: &[&Needle],
        filler: u8,
    ) {
        let mut shown = self.shown.clone();
        for start in 0..shown.len() {
            let wanted = if start == 0 { at_start } else { anywhere };
            while let Some(end) = wanted.iter().find_map(|n| n.end_at(&shown, start)) {
                let Some((at, raw)) = (start..end)
                    .rev()
                    .find_map(|at| self.owner.get(at).copied().flatten().map(|raw| (at, raw)))
                else {
                    break;
                };
                if let Some(slot) = shown.get_mut(at) {
                    *slot = filler;
                }
                if let Some(byte) = bytes.get_mut(raw) {
                    *byte = filler;
                }
            }
        }
    }
}

/// Replace bytes of `bytes` until no needle appears in any shape the terminal
/// shows them in, and return the result (the same length).
///
/// The shapes are the log trace's rendering, the bytes with C0 and DEL
/// removed, and the hex-decoded name (the lowercase hex encoding of a needle,
/// in either case, in the raw bytes or the bytes with controls removed). Each is
/// scanned left to right; while a needle matches at a position, one raw byte
/// inside the match that the shape shows as itself is replaced by a printable
/// byte that is neither `\` nor `"` and occurs in no needle and in no hex
/// digit set. That byte is in no needle in any shape, so a replacement removes
/// a match and creates none in any shape, no byte is replaced twice, and one
/// scan per shape is enough. A needle that could match with no such byte would
/// have to fit inside one `\xNN` escape, so every needle must have at least
/// four characters; the targets assert it.
///
/// A needle is also broken where it starts the rendering with one to
/// [`MAX_SUPPLIED_PREFIX`] of its leading characters missing (at least
/// [`MIN_ANCHORED_LEN`] kept): the trace supplies those itself.
///
/// Empty needles are ignored.
#[must_use]
pub fn break_shown_spellings(mut bytes: Vec<u8>, needles: &[&str]) -> Vec<u8> {
    let plain: Vec<Needle> = needles
        .iter()
        .filter(|needle| !needle.is_empty())
        .map(|needle| Needle::exact(needle.as_bytes()))
        .collect();
    let hexed: Vec<Needle> = plain.iter().map(|n| Needle::hex_of(&n.text)).collect();
    let mut suffixes: Vec<Needle> = Vec::new();
    for needle in &plain {
        for dropped in 1..=MAX_SUPPLIED_PREFIX {
            if let Some(suffix) = needle.text.get(dropped..)
                && suffix.len() >= MIN_ANCHORED_LEN
            {
                suffixes.push(Needle::exact(suffix));
            }
        }
    }
    let forbidden: Vec<&Needle> = plain.iter().chain(&hexed).collect();
    let Some(filler) = filler_byte(&forbidden) else {
        return bytes;
    };

    let plain_refs: Vec<&Needle> = plain.iter().collect();
    let anchored: Vec<&Needle> = plain.iter().chain(&suffixes).collect();
    Shape::rendering(&bytes).break_matches(&mut bytes, &plain_refs, &anchored, filler);

    let everywhere: Vec<&Needle> = plain.iter().chain(&hexed).collect();
    Shape::without_controls(&bytes).break_matches(&mut bytes, &everywhere, &everywhere, filler);

    let hex_refs: Vec<&Needle> = hexed.iter().collect();
    Shape::raw(&bytes).break_matches(&mut bytes, &hex_refs, &hex_refs, filler);
    bytes
}

/// A printable byte, not `\` or `"`, that no needle holds in either case.
fn filler_byte(needles: &[&Needle]) -> Option<u8> {
    PREFERRED_FILLERS
        .into_iter()
        .chain(0x20..=0x7e)
        .find(|byte| {
            *byte != b'\\'
                && *byte != b'"'
                && needles.iter().all(|needle| {
                    !needle.text.contains(&byte.to_ascii_lowercase())
                        && !needle.text.contains(&byte.to_ascii_uppercase())
                })
        })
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
        let broken = break_shown_spellings(raw.clone(), &["46555a"]);
        assert_eq!(broken.len(), raw.len());
        assert!(!shown(&broken).contains("46555a"));
        assert_eq!(broken.first(), Some(&0x14), "the control byte is kept");
    }

    #[test]
    fn clean_bytes_and_empty_needles_are_left_alone() {
        let raw = b"nothing \x01 here".to_vec();
        assert_eq!(break_shown_spellings(raw.clone(), &["abcd", ""]), raw);
        assert_eq!(break_shown_spellings(raw.clone(), &[]), raw);
    }

    #[test]
    fn the_filler_is_in_no_needle() {
        let broken = break_shown_spellings(b"~~~~".to_vec(), &["~~~~", "`|"]);
        assert!(!shown(&broken).contains("~~~~"));
        assert_eq!(broken.iter().copied().filter(|b| *b == b'^').count(), 1);
    }

    #[test]
    fn a_needle_missing_its_first_characters_is_broken_only_at_the_start() {
        let at_start = break_shown_spellings(b"cdefgh".to_vec(), &["abcdefgh"]);
        assert_ne!(at_start, b"cdefgh");
        let later = b"x cdefgh".to_vec();
        assert_eq!(break_shown_spellings(later.clone(), &["abcdefgh"]), later);
        // Up to five leading characters may be supplied by the trace.
        let long = "abcdefghijkl";
        for dropped in 1..=5 {
            let raw = long.get(dropped..).unwrap_or_default().as_bytes().to_vec();
            assert_ne!(
                break_shown_spellings(raw.clone(), &[long]),
                raw,
                "{dropped}"
            );
        }
        let six = long.get(6..).unwrap_or_default().as_bytes().to_vec();
        assert_eq!(break_shown_spellings(six.clone(), &[long]), six);
        // Four characters must stay: three is not enough to be a spelling.
        let short = b"fgh".to_vec();
        assert_eq!(break_shown_spellings(short.clone(), &["abcdefgh"]), short);
    }
}
