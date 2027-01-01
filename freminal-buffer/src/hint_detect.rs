// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Detection of addresses, hashes and numbers in one line of terminal output,
//! so that they can be picked from the screen and copied.
//!
//! URLs are not found here: [`crate::url_detect`] does that.
//!
//! The text is chosen by whatever writes to the terminal, so the work must be
//! linear in its length. This is written by hand rather than with a regular
//! expression, whose iteration over all matches can cost the square of the
//! length.
//!
//! Each kind has a detector, which splits the text once into runs: the longest
//! stretches made only of the bytes that the kind can hold. A run is judged
//! whole, after `.` is trimmed from both of its ends. A run over its kind's
//! limit has no match; it is never shortened to fit, because part of an address
//! or of a number is a different one.
//!
//! Matches do not overlap. Where two would, the kind listed first in
//! [`HintKind`] wins.
//!
//! Each kind splits the text by its own bytes, so a run that one kind refuses
//! can still hold a match of another. `2001:db8:::` is not an IPv6 address, but
//! `2001` in it is reported as a number.
//!
//! Known misses, which follow from telling what a run is by what it holds:
//!
//! - An abbreviated hash with no letter is reported as a number.
//! - An abbreviated hash with no digit is not found.
//! - An IPv6 address with no decimal digit, such as `dead::beef`, is not found,
//!   because it cannot be told from a path in source code.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::ops::Range;

/// The shortest hash reported: git abbreviates an object name to seven digits
/// by default.
pub const MIN_HASH_BYTES: usize = 7;

/// The longest hash reported: a SHA-256 digest written in hexadecimal.
pub const MAX_HASH_BYTES: usize = 64;

/// The shortest number reported. Anything shorter is as quick to type as to
/// pick, and there is so much of it that it would crowd out everything else.
pub const MIN_NUMBER_BYTES: usize = 4;

/// The longest number reported. The same as [`MAX_HASH_BYTES`], so that a hash
/// that happens to hold no letter is still found, as a number.
pub const MAX_NUMBER_BYTES: usize = MAX_HASH_BYTES;

/// The longest IPv4 address: `255.255.255.255`.
pub const MAX_IPV4_BYTES: usize = 15;

/// The longest zone after the `%` of an IPv6 address: Linux limits an interface
/// name to 16 bytes, the last of which ends the string.
pub const MAX_IPV6_ZONE_BYTES: usize = 15;

/// The longest run that can hold an IPv6 address: 45 bytes of address with an
/// IPv4 tail, the `%`, the zone, and one `:` that follows it in running text.
pub const MAX_IPV6_BYTES: usize = 45 + 1 + MAX_IPV6_ZONE_BYTES + 1;

/// The most times each detector reads any one byte of the text: once to split
/// the text into runs, and once to copy a run that it looks inside.
///
/// [`find_hints_with`] therefore reads at most [`max_reads`] bytes.
pub const MAX_READS_PER_BYTE: usize = 2;

/// What a [`HintMatch`] is, in order of precedence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HintKind {
    /// An IPv6 address, with its zone if it has one.
    Ipv6,
    /// An IPv4 address in dotted decimal.
    Ipv4,
    /// A hexadecimal hash, whole or abbreviated.
    Hash,
    /// A run of decimal digits.
    Number,
}

/// A detected range within a line's byte buffer.
///
/// Offsets are half-open: `[byte_start, byte_end)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HintMatch {
    /// What was found.
    pub kind: HintKind,
    /// Inclusive start byte offset.
    pub byte_start: usize,
    /// Exclusive end byte offset.
    pub byte_end: usize,
}

/// How one kind is found. Everything that is particular to a kind is here.
#[derive(Clone, Copy)]
struct Detector {
    kind: HintKind,
    /// Whether a byte can be part of a run of this kind.
    in_run: fn(u8) -> bool,
    /// The longest run, after trimming, that is looked at.
    max_run_bytes: usize,
    /// How many bytes from the start of the run are the match, if any are.
    accept: fn(&[u8]) -> Option<usize>,
}

/// The detectors, in order of precedence.
const DETECTORS: &[Detector] = &[
    Detector {
        kind: HintKind::Ipv6,
        in_run: is_ipv6_byte,
        max_run_bytes: MAX_IPV6_BYTES,
        accept: accept_ipv6,
    },
    Detector {
        kind: HintKind::Ipv4,
        in_run: is_token_byte,
        max_run_bytes: MAX_IPV4_BYTES,
        accept: accept_ipv4,
    },
    Detector {
        kind: HintKind::Hash,
        in_run: is_token_byte,
        max_run_bytes: MAX_HASH_BYTES,
        accept: accept_hash,
    },
    Detector {
        kind: HintKind::Number,
        in_run: is_token_byte,
        max_run_bytes: MAX_NUMBER_BYTES,
        accept: accept_number,
    },
];

/// The size of the buffer that holds any run a detector looks at.
const RUN_BUFFER_BYTES: usize = longest_run(DETECTORS);

const fn longest_run(mut detectors: &[Detector]) -> usize {
    let mut longest = 0;
    while let [first, rest @ ..] = detectors {
        if first.max_run_bytes > longest {
            longest = first.max_run_bytes;
        }
        detectors = rest;
    }
    longest
}

/// An ASCII letter, a digit or `_`. No byte above `0x7f` is one, so a frame or
/// a quotation mark beside a match ends its run and does not hide it.
const fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// A byte of an IPv4 address, a hash or a number. The `.` keeps the pieces of a
/// dotted name in one run, so that none of them is reported alone.
const fn is_token_byte(byte: u8) -> bool {
    is_word_byte(byte) || byte == b'.'
}

const fn is_ipv6_byte(byte: u8) -> bool {
    is_token_byte(byte) || byte == b':' || byte == b'%'
}

fn accept_ipv6(run: &[u8]) -> Option<usize> {
    // The colon of `from fe80::1: icmp_seq` belongs to the sentence. That of
    // `fe80::` belongs to the address.
    let matched = match run.strip_suffix(b":") {
        Some(before) if !before.ends_with(b":") => before,
        _ => run,
    };
    let text = std::str::from_utf8(matched).ok()?;
    let address = match text.split_once('%') {
        Some((address, zone)) => {
            let is_zone =
                (1..=MAX_IPV6_ZONE_BYTES).contains(&zone.len()) && zone.bytes().all(is_token_byte);
            is_zone.then_some(address)?
        }
        None => text,
    };
    // `a::b` in source code parses as an address.
    if !address.bytes().any(|byte| byte.is_ascii_digit()) {
        return None;
    }
    address.parse::<Ipv6Addr>().ok()?;
    Some(matched.len())
}

fn accept_ipv4(run: &[u8]) -> Option<usize> {
    std::str::from_utf8(run).ok()?.parse::<Ipv4Addr>().ok()?;
    Some(run.len())
}

fn accept_hash(run: &[u8]) -> Option<usize> {
    let one_case =
        !(run.iter().any(u8::is_ascii_lowercase) && run.iter().any(u8::is_ascii_uppercase));
    let is_hash = run.len() >= MIN_HASH_BYTES
        && run.iter().all(u8::is_ascii_hexdigit)
        && one_case
        && run.iter().any(u8::is_ascii_alphabetic)
        && run.iter().any(u8::is_ascii_digit);
    is_hash.then_some(run.len())
}

fn accept_number(run: &[u8]) -> Option<usize> {
    let is_number = run.len() >= MIN_NUMBER_BYTES && run.iter().all(u8::is_ascii_digit);
    is_number.then_some(run.len())
}

/// The most bytes that [`find_hints_with`] reads of a text of `len` bytes.
#[must_use]
pub const fn max_reads(len: usize) -> usize {
    len.saturating_mul(DETECTORS.len())
        .saturating_mul(MAX_READS_PER_BYTE)
}

/// Find every address, hash and number in `bytes`.
///
/// The matches are in ascending order and do not overlap.
#[must_use]
pub fn find_hints_bytes(bytes: &[u8]) -> Vec<HintMatch> {
    find_hints_with(bytes.len(), |at| bytes.get(at).copied().unwrap_or_default())
}

/// [`find_hints_bytes`] for a text of `len` bytes read through `byte_at`, which
/// is only asked for offsets below `len`.
///
/// This lets a test count the reads, which must not exceed [`max_reads`].
#[must_use]
pub fn find_hints_with(len: usize, byte_at: impl FnMut(usize) -> u8) -> Vec<HintMatch> {
    search::<RUN_BUFFER_BYTES>(DETECTORS, len, byte_at)
}

/// Run `detectors`, listed in order of precedence, over the text. A run that
/// does not fit in `BUFFER` bytes has no match.
fn search<const BUFFER: usize>(
    detectors: &[Detector],
    len: usize,
    mut byte_at: impl FnMut(usize) -> u8,
) -> Vec<HintMatch> {
    let mut buffer = [0; BUFFER];
    detectors.iter().fold(Vec::new(), |kept, detector| {
        let found = detector.find(len, &mut byte_at, &mut buffer);
        merge(kept, found)
    })
}

impl Detector {
    /// Every match of this kind, in ascending order.
    fn find(
        &self,
        len: usize,
        byte_at: &mut impl FnMut(usize) -> u8,
        buffer: &mut [u8],
    ) -> Vec<HintMatch> {
        let mut found = Vec::new();
        // The current run without the dots at its ends. Following it as the
        // bytes go by means that trimming reads nothing again.
        let mut run: Option<Range<usize>> = None;
        // One step past the end, to finish a run that reaches it.
        for at in 0..=len {
            let byte = (at < len).then(|| byte_at(at));
            match byte.filter(|&byte| (self.in_run)(byte)) {
                Some(b'.') => {}
                Some(_) => run = Some(run.map_or(at, |run| run.start)..at + 1),
                None => {
                    if let Some(run) = run.take()
                        && let Some(hint) = self.judge(run, byte_at, buffer)
                    {
                        found.push(hint);
                    }
                }
            }
        }
        found
    }

    /// The match in one trimmed run. A run over the limit is not looked inside.
    fn judge(
        &self,
        run: Range<usize>,
        byte_at: &mut impl FnMut(usize) -> u8,
        buffer: &mut [u8],
    ) -> Option<HintMatch> {
        if run.len() > self.max_run_bytes {
            return None;
        }
        let copy = buffer.get_mut(..run.len())?;
        for (slot, at) in copy.iter_mut().zip(run.clone()) {
            *slot = byte_at(at);
        }
        let matched = (self.accept)(copy)?;
        Some(HintMatch {
            kind: self.kind,
            byte_start: run.start,
            byte_end: run.start + matched,
        })
    }
}

/// Merge two ascending lists of matches that do not overlap within themselves,
/// leaving out each of `later` that overlaps one of `earlier`.
fn merge(earlier: Vec<HintMatch>, later: Vec<HintMatch>) -> Vec<HintMatch> {
    let mut merged = Vec::with_capacity(earlier.len() + later.len());
    let mut earlier = earlier.into_iter().peekable();
    for hint in later {
        while let Some(before) = earlier.next_if(|kept| kept.byte_end <= hint.byte_start) {
            merged.push(before);
        }
        if earlier
            .peek()
            .is_none_or(|kept| hint.byte_end <= kept.byte_start)
        {
            merged.push(hint);
        }
    }
    merged.extend(earlier);
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use HintKind::{Hash, Ipv4, Ipv6, Number};

    /// The kind and text of every match in `text`.
    fn found(text: &str) -> Vec<(HintKind, &str)> {
        find_hints_bytes(text.as_bytes())
            .into_iter()
            .map(|hint| (hint.kind, &text[hint.byte_start..hint.byte_end]))
            .collect()
    }

    /// The matches in `text`, and how many bytes were read to find them.
    fn counted(text: &[u8]) -> (Vec<HintMatch>, usize) {
        let mut reads = 0;
        let hints = find_hints_with(text.len(), |at| {
            reads += 1;
            text[at]
        });
        assert!(
            reads <= max_reads(text.len()),
            "{reads} reads of {} bytes",
            text.len()
        );
        (hints, reads)
    }

    #[track_caller]
    fn assert_each(kind: HintKind, texts: &[&str]) {
        for text in texts {
            assert_eq!(found(text), [(kind, *text)], "{text:?}");
        }
    }

    #[track_caller]
    fn assert_none(texts: &[&str]) {
        for text in texts {
            assert_eq!(found(text), [], "{text:?}");
        }
    }

    #[test]
    fn ipv6_addresses_are_found() {
        assert_each(
            Ipv6,
            &[
                "::1",
                "fe80::",
                "2001:db8::8a2e:370:7334",
                "2001:DB8:0:0:0:0:0:1",
                "::ffff:192.168.0.1",
                "fe80::1%eth0",
                "fe80::1%enp0s31f6.100",
                "fe80::1%2",
                "fe80::1%br_lan",
            ],
        );
    }

    #[test]
    fn text_that_is_not_an_ipv6_address_is_not_one() {
        assert_none(&[
            "::",
            "a::b",
            "dead::beef",
            // The digit has to be in the address, not in the zone.
            "a::b%eth0",
            "1:2:3",
            "1::2::3",
            "1:::",
            "fe80::1%",
            "fe80::1%eth0%1",
            "fe80::1%et:h0",
            "12:34",
            "::g1",
        ]);
    }

    #[test]
    fn one_trailing_colon_of_the_sentence_is_dropped() {
        assert_eq!(found("from fe80::1: icmp_seq"), [(Ipv6, "fe80::1")]);
        assert_eq!(found("fe80::1%eth0: up"), [(Ipv6, "fe80::1%eth0")]);
        // Three colons are no address, though a number is left in what is there.
        assert_eq!(found("2001:db8::: up"), [(Number, "2001")]);
        assert_eq!(found("net 2001:db8:: up"), [(Ipv6, "2001:db8::")]);
    }

    #[test]
    fn ipv4_addresses_are_found() {
        assert_each(Ipv4, &["0.0.0.0", "10.1.2.3", "192.168.100.200"]);
    }

    #[test]
    fn text_that_is_not_an_ipv4_address_is_not_one() {
        assert_none(&[
            "1.2.3",
            "1.2.3.4.5",
            "256.1.1.1",
            "01.2.3.4",
            "1..2.3",
            "v1.2.3.4",
        ]);
    }

    #[test]
    fn hashes_of_one_case_are_found() {
        assert_each(Hash, &["abc1234", "ABC1234", "0123456789abcdef"]);
    }

    #[test]
    fn text_that_is_not_a_hash_is_not_one() {
        assert_none(&[
            // Both cases.
            "abC1234",
            // No digit.
            "deadbeef",
            // Not hexadecimal.
            "abc123g",
            "0xabc1234",
            "abc_1234",
            "abc.1234",
        ]);
    }

    #[test]
    fn numbers_are_found() {
        assert_each(Number, &["1234", "0000", "18446744073709551615"]);
        // A hash with no letter cannot be told from a number.
        assert_each(Number, &["1234567"]);
    }

    #[test]
    fn text_that_is_not_a_number_is_not_one() {
        assert_none(&["1234a", "12_34", "3.14159", "v1234"]);
    }

    #[test]
    fn a_hash_has_a_shortest_and_a_longest_length() {
        let digits = "a1".repeat(33);
        assert_none(&[&digits[..6]]);
        assert_each(Hash, &[&digits[..7], &digits[..64]]);
        assert_none(&[&digits[..65]]);
    }

    #[test]
    fn a_number_has_a_shortest_and_a_longest_length() {
        let digits = "1".repeat(65);
        assert_none(&[&digits[..3]]);
        assert_each(Number, &[&digits[..4], &digits[..64]]);
        assert_none(&[&digits[..65]]);
    }

    #[test]
    fn the_longest_ipv4_address_is_found_and_nothing_longer() {
        let longest = "255.255.255.255";
        assert_eq!(longest.len(), MAX_IPV4_BYTES);
        assert_each(Ipv4, &[longest]);
        assert_none(&["255.255.255.2555", "1255.255.255.255"]);
    }

    /// Nothing over [`MAX_IPV4_BYTES`] parses, so only the reads show that such
    /// a run is skipped rather than looked at.
    #[test]
    fn a_run_over_the_ipv4_limit_is_not_looked_inside() {
        let four_scans = |len| 4 * len;
        // IPv6, IPv4, hash and number each copy a run of 15 digits.
        let (hints, reads) = counted(&[b'1'; MAX_IPV4_BYTES]);
        assert_eq!(hints.len(), 1);
        assert_eq!(reads, four_scans(MAX_IPV4_BYTES) + 4 * MAX_IPV4_BYTES);
        // IPv4 does not copy a run of 16.
        let (hints, reads) = counted(&[b'1'; MAX_IPV4_BYTES + 1]);
        assert_eq!(hints.len(), 1);
        assert_eq!(
            reads,
            four_scans(MAX_IPV4_BYTES + 1) + 3 * (MAX_IPV4_BYTES + 1)
        );
    }

    #[test]
    fn the_longest_ipv6_address_is_found_and_nothing_longer() {
        let longest = "ffff:ffff:ffff:ffff:ffff:ffff:255.255.255.255%abcdefghijklmno";
        assert_eq!(longest.len(), MAX_IPV6_BYTES - 1);
        assert_each(Ipv6, &[longest]);
        let with_colon = format!("{longest}:");
        assert_eq!(with_colon.len(), MAX_IPV6_BYTES);
        assert_eq!(found(&with_colon), [(Ipv6, longest)]);
        // A zone one byte too long, with and without room for it in the run.
        // The IPv4 tail of the long one is still an address by itself.
        assert_eq!(found(&format!("{longest}p")), [(Ipv4, "255.255.255.255")]);
        assert_none(&["fe80::1%abcdefghijklmnop"]);
        assert_each(Ipv6, &["fe80::1%abcdefghijklmno"]);
    }

    /// Nothing over [`MAX_IPV6_BYTES`] parses, so only the reads show that such
    /// a run is skipped. No other detector takes a `:`.
    #[test]
    fn a_run_over_the_ipv6_limit_is_not_looked_inside() {
        let (_, reads) = counted(&[b':'; MAX_IPV6_BYTES]);
        assert_eq!(reads, 5 * MAX_IPV6_BYTES);
        let (_, reads) = counted(&[b':'; MAX_IPV6_BYTES + 1]);
        assert_eq!(reads, 4 * (MAX_IPV6_BYTES + 1));
    }

    #[test]
    fn dots_at_the_ends_of_a_run_are_trimmed_before_it_is_measured() {
        assert_eq!(found("took ...1234..."), [(Number, "1234")]);
        assert_eq!(found("see 10.0.0.1."), [(Ipv4, "10.0.0.1")]);
        assert_eq!(found("..fe80::1."), [(Ipv6, "fe80::1")]);
        let number = "1".repeat(MAX_NUMBER_BYTES);
        assert_eq!(found(&format!(".{number}.")), [(Number, number.as_str())]);
        assert_none(&[".", "...", ".123."]);
    }

    #[test]
    fn text_around_a_match_does_not_hide_it() {
        assert_eq!(found("pid=12345,"), [(Number, "12345")]);
        assert_eq!(
            found("127.0.0.1:8080"),
            [(Ipv4, "127.0.0.1"), (Number, "8080")]
        );
        assert_eq!(found("[::1]:8080"), [(Ipv6, "::1"), (Number, "8080")]);
        assert_eq!(found("(abc1234)"), [(Hash, "abc1234")]);
        assert_eq!(found("│abc1234│"), [(Hash, "abc1234")]);
        assert_eq!(found("“10.0.0.1”"), [(Ipv4, "10.0.0.1")]);
        assert_eq!(found("é::1é"), [(Ipv6, "::1")]);
    }

    #[test]
    fn offsets_are_in_bytes() {
        assert_eq!(
            find_hints_bytes("é 1234".as_bytes()),
            [HintMatch {
                kind: Number,
                byte_start: 3,
                byte_end: 7,
            }]
        );
    }

    #[test]
    fn the_kind_listed_first_wins_an_overlap() {
        // Over IPv4, over a hash and over a number.
        assert_each(Ipv6, &["::ffff:10.0.0.1", "fe80::1%abc1234", "::1234"]);
    }

    #[test]
    fn matches_of_all_kinds_come_out_in_the_order_of_the_text() {
        assert_eq!(
            found("1111 abc1234 10.0.0.1 ::1 2222 fe80::2 3333"),
            [
                (Number, "1111"),
                (Hash, "abc1234"),
                (Ipv4, "10.0.0.1"),
                (Ipv6, "::1"),
                (Number, "2222"),
                (Ipv6, "fe80::2"),
                (Number, "3333"),
            ]
        );
    }

    #[test]
    fn a_merge_keeps_matches_that_touch_and_drops_those_that_overlap() {
        let hint = |kind, byte_start, byte_end| HintMatch {
            kind,
            byte_start,
            byte_end,
        };
        let earlier = vec![hint(Ipv6, 4, 8), hint(Ipv6, 12, 16)];
        let later = vec![
            hint(Number, 0, 4),
            hint(Number, 7, 9),
            hint(Number, 8, 12),
            hint(Number, 16, 20),
        ];
        assert_eq!(
            merge(earlier, later),
            [
                hint(Number, 0, 4),
                hint(Ipv6, 4, 8),
                hint(Number, 8, 12),
                hint(Ipv6, 12, 16),
                hint(Number, 16, 20),
            ]
        );
    }

    #[test]
    fn a_detector_is_all_that_a_new_kind_needs() {
        const PATHS: Detector = Detector {
            kind: Hash,
            in_run: |byte| is_token_byte(byte) || byte == b'/',
            max_run_bytes: 100,
            accept: |run| run.contains(&b'/').then_some(run.len()),
        };
        const BUFFER: usize = longest_run(&[PATHS]);
        let text = format!("src/1234 5678 /{}", "a".repeat(99));
        let run = |detectors: &[Detector]| {
            search::<BUFFER>(detectors, text.len(), |at| text.as_bytes()[at])
                .into_iter()
                .map(|hint| (hint.kind, &text[hint.byte_start..hint.byte_end]))
                .collect::<Vec<_>>()
        };

        let mut first = vec![PATHS];
        first.extend_from_slice(DETECTORS);
        assert_eq!(
            run(&first),
            [(Hash, "src/1234"), (Number, "5678"), (Hash, &text[14..])]
        );

        let mut last = DETECTORS.to_vec();
        last.push(PATHS);
        assert_eq!(
            run(&last),
            [(Number, "1234"), (Number, "5678"), (Hash, &text[14..])]
        );
    }

    #[test]
    fn a_run_that_does_not_fit_the_buffer_has_no_match() {
        let text = b"1234567 1234";
        let hints = search::<4>(DETECTORS, text.len(), |at| text[at]);
        assert_eq!(
            hints,
            [HintMatch {
                kind: Number,
                byte_start: 8,
                byte_end: 12,
            }]
        );
    }

    /// The reads of `unit` repeated `count` times, checked to grow with the
    /// length and to find `matches_per_unit` matches in each repeat.
    #[track_caller]
    fn assert_linear(unit: &str, count: usize, matches_per_unit: usize) {
        let (hints, reads) = counted(unit.repeat(count).as_bytes());
        assert_eq!(hints.len(), count * matches_per_unit, "{unit:?}");
        let (hints, twice) = counted(unit.repeat(2 * count).as_bytes());
        assert_eq!(hints.len(), 2 * count * matches_per_unit, "{unit:?}");
        // Every detector reads every byte.
        assert!(reads >= 4 * unit.len() * count, "{unit:?}: {reads}");
        assert_eq!(twice, 2 * reads, "{unit:?}");
    }

    /// Text that is one run, however long, is read once by each detector.
    #[test]
    fn a_long_run_is_read_once_by_each_detector() {
        const MEGABYTE: usize = 1 << 20;
        let dots = vec![b'.'; MEGABYTE];
        let mut digits_then_dots = vec![b'1'; MEGABYTE / 2];
        digits_then_dots.resize(MEGABYTE, b'.');
        for text in [
            vec![b'a'; MEGABYTE],
            vec![b'1'; MEGABYTE],
            dots,
            digits_then_dots,
        ] {
            for len in [MEGABYTE / 2, MEGABYTE] {
                let (hints, reads) = counted(&text[..len]);
                assert_eq!(hints, []);
                assert_eq!(reads, 4 * len);
            }
        }
    }

    #[test]
    fn colons_and_percent_signs_alone_are_read_in_linear_time() {
        const MEGABYTE: usize = 1 << 20;
        for &byte in b":%" {
            for len in [MEGABYTE / 2, MEGABYTE] {
                let (hints, reads) = counted(&vec![byte; len]);
                assert_eq!(hints, []);
                assert_eq!(reads, 4 * len);
            }
        }
    }

    #[test]
    fn many_runs_are_read_in_linear_time() {
        // Runs of one byte.
        assert_linear("a ", 10_000, 0);
        assert_linear(": ", 10_000, 0);
        // Matches as close as they can be.
        assert_linear("::1 ", 10_000, 1);
        assert_linear("1234 ", 10_000, 1);
        assert_linear("abc1234 ", 10_000, 1);
        assert_linear("1.1.1.1 ", 10_000, 1);
        // The longest runs that are looked inside.
        assert_linear(&format!("{} ", "1".repeat(MAX_NUMBER_BYTES)), 1_000, 1);
        assert_linear(&format!("{} ", ":".repeat(MAX_IPV6_BYTES)), 1_000, 0);
    }

    /// Every byte is in a run that every detector copies, so the bound can be
    /// neither lower nor higher.
    #[test]
    fn the_read_bound_is_reached_when_every_detector_copies_every_byte() {
        let (_, reads) = counted(&[b'1'; 15]);
        assert_eq!(reads, max_reads(15));
    }

    #[test]
    fn the_read_bound_counts_every_detector() {
        assert_eq!(max_reads(10), 10 * DETECTORS.len() * MAX_READS_PER_BYTE);
        assert_eq!(max_reads(usize::MAX), usize::MAX);
    }
}
