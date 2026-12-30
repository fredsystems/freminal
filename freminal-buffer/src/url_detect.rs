// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Auto-detection of plain URLs (http, https, file, ftp, mailto) in terminal
//! output.
//!
//! This module is consumed by [`crate::buffer::Buffer`]'s flatten cache. For
//! each row's byte buffer (built from cell `TChar::as_bytes()` in the same
//! pass that produces `chars` and `tags`), [`find_urls_bytes`] returns the
//! byte ranges where URLs were detected. Callers translate those byte ranges
//! into character ranges via a parallel `byte_to_char` map, and splice the
//! resulting ranges into the per-row `FormatTag` vec as `FormatTag.url =
//! Some(Arc<Url>)`.
//!
//! Design decisions:
//!
//! - Byte-based regex (`regex::bytes::Regex`) avoids a `String` allocation
//!   per row. The input is already UTF-8 bytes from `TChar::as_bytes()`.
//! - A single shared `LazyLock<Regex>` keeps compilation cost off the hot
//!   path.
//! - Termination uses the common GitHub-Flavored-Markdown heuristic: match
//!   runs until a whitespace or control byte. Trailing punctuation that is
//!   almost always sentence punctuation (`.,;:!?`) and unbalanced closers
//!   (`)`, `]`, `}`, `>`) is stripped.
//! - OSC 8 precedence is enforced by the caller (flatten merge step), not
//!   here.

use regex::bytes::Regex;
use std::sync::LazyLock;

/// The longest URL that becomes a link, in bytes.
///
/// RFC 9110 (section 4.1) recommends that senders and recipients support URIs
/// of at least 8000 octets, and common web servers stop at about 8 KiB. A
/// longer match gets no link. It is never shortened to fit: a shortened URL is
/// a different address, which is worse to open than nothing.
pub const MAX_DETECTED_URL_BYTES: usize = 8192;

/// The most text of one row that is searched for URLs, in bytes.
///
/// This is what bounds the search of a whole window, whose rows can all change
/// at once. Ordinary text is far below it: a row of 400 columns holds at most
/// 1600 bytes of single code points. A text sizing block can hold 4096 bytes in
/// one cell, so without a bound a row could hold hundreds of kilobytes. A row
/// over it has no detected links; OSC 8 links are not affected.
pub const MAX_ROW_SCAN_BYTES: usize = 8192;

/// The most text of one soft-wrapped line that is searched for URLs, in bytes.
///
/// A window of 400 by 100 ASCII cells is 40,000 bytes, so a line that fills an
/// ordinary window is below it. The rows of a line are searched together only
/// when a URL may run from one into the next. When such a line is over the
/// limit it has no detected links, because searching its rows apart would link
/// the first piece of a wrapped URL. Otherwise each row keeps its own links.
pub const MAX_WRAPPED_LINE_SCAN_BYTES: usize = 65_536;

/// A detected URL range within a row's byte buffer.
///
/// Offsets are half-open: `[byte_start, byte_end)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UrlMatch {
    /// Inclusive start byte offset into the row's byte buffer.
    pub byte_start: usize,
    /// Exclusive end byte offset into the row's byte buffer.
    pub byte_end: usize,
    /// `true` when the **raw regex match**, before trailing-punctuation
    /// trimming, reached the very end of `bytes`.
    ///
    /// This is the precise signal that a match *might* be a DECAWM-wrapped
    /// URL continuing onto the next physical row: wrapping only ever occurs
    /// at the row's exact last column, so a URL that got cut off by wrapping
    /// always has its raw match extend to the row's last byte — regardless
    /// of whether `trim_trailing` then stripped a few trailing punctuation
    /// bytes from the reported `byte_end`. A URL that ends naturally mid-row
    /// (followed by whitespace, a control byte, or simply the end of typed
    /// text) does not reach the buffer end and this is `false`.
    pub touches_buffer_end: bool,
}

/// Regex matching plain URLs for any of the supported schemes.
///
/// Matches as much non-whitespace/non-control text as possible after the
/// scheme. Trailing punctuation stripping is done in a post-pass so the
/// regex itself can stay simple and fast.
///
/// The pattern is a compile-time constant and is exercised by this
/// module's unit tests (`tests::plain_https` et al.). If the pattern
/// somehow fails to compile we fall back to an empty regex — effectively
/// disabling URL detection rather than panicking.
static URL_REGEX: LazyLock<Regex> = LazyLock::new(build_url_regex);

/// Build the URL-detection regex. Split out of the `LazyLock` closure so
/// its local `#[allow]` has a clear scope.
#[allow(
    clippy::expect_used,
    reason = "PATTERN is a compile-time constant exercised by unit tests; \
              fallback path is unreachable in practice but still avoids \
              panicking by returning a never-matching empty regex"
)]
fn build_url_regex() -> Regex {
    // `\S` in the bytes regex = any byte that is not ASCII whitespace. The
    // `(?-u)` flag disables Unicode-aware character classes for consistent
    // byte behaviour.
    //
    // The `[^\s\x00-\x1f\x7f]` class also excludes control characters, which
    // we never want inside a URL.
    //
    // Schemes:
    //   - http://, https://, file://, ftp://  → require `://`
    //   - mailto:                              → requires only `:`
    const PATTERN: &str = r"(?-u)(?:https?://|file://|ftp://|mailto:)[^\s\x00-\x1f\x7f]+";
    Regex::new(PATTERN).unwrap_or_else(|_| {
        // An empty regex compiles on every platform and matches nothing of
        // interest; this keeps the static initialiser infallible without a
        // runtime panic in the astronomically unlikely case the constant
        // regex fails to build.
        Regex::new("$^").expect("$^ is a trivially valid regex")
    })
}

/// The scheme literals matched by `URL_REGEX`.
///
/// Kept in sync with `build_url_regex`'s `PATTERN` by hand (a unit test
/// checks every entry is detected): the regex alternation and this list serve
/// different purposes, since the regex needs the full literals and
/// `row_tail_could_be_wrapped_scheme` needs partial prefixes of them.
///
/// Public so the GUI's link allow-list (`freminal/src/gui/link_open.rs`) can
/// assert that every scheme auto-detection produces is also openable; a
/// scheme added here without a matching allow-list entry then fails a test
/// instead of silently producing links that refuse to open.
pub const AUTO_DETECT_SCHEMES: &[&[u8]] =
    &[b"https://", b"http://", b"ftp://", b"file://", b"mailto:"];

/// Shortest partial-scheme-prefix length considered a signal that a soft
/// wrap might have split a URL's *scheme* across the row boundary.
///
/// A wrap landing within the first `MIN_PARTIAL_SCHEME_LEN` bytes of a
/// scheme (e.g. right after just "h" or "ht") is not caught by
/// [`row_tail_could_be_wrapped_scheme`] — that would require the URL to
/// start within the row's last 1-2 columns, an exceedingly narrow
/// coincidence, and checking for it would mean flagging every wrapped row
/// whose last byte happens to be 'h', 'f', or 'm' (all fairly common in
/// ordinary wrapped prose) as a candidate. `3` catches the much more likely
/// case of a wrap landing after most of the scheme identifier (e.g. after
/// "htt", "ftp", "fil", "mai") while keeping coincidental matches on
/// ordinary text rare.
const MIN_PARTIAL_SCHEME_LEN: usize = 3;

/// Returns `true` when `bytes` ends with a **partial** (incomplete) prefix
/// of one of the schemes [`find_urls_bytes`] recognizes.
///
/// A `true` result means a soft wrap may have split the scheme itself across
/// this row and the next, so [`find_urls_bytes`] found *no match at all* on
/// this row (unlike a URL that wraps after the scheme is complete, which
/// still produces a [`UrlMatch`] with [`UrlMatch::touches_buffer_end`] set).
///
/// See `MIN_PARTIAL_SCHEME_LEN` for the false-positive/completeness
/// trade-off in how short a partial prefix is recognized.
#[must_use]
pub fn row_tail_could_be_wrapped_scheme(bytes: &[u8]) -> bool {
    AUTO_DETECT_SCHEMES.iter().any(|scheme| {
        (MIN_PARTIAL_SCHEME_LEN..scheme.len()).any(|len| bytes.ends_with(&scheme[..len]))
    })
}

/// Find all URL matches in `bytes`.
///
/// Returns ranges relative to `bytes`. Trailing sentence punctuation and
/// unbalanced brackets are stripped so that common patterns like
/// `see https://example.com.` yield `https://example.com` and
/// `(see https://example.com)` yields `https://example.com` (without the
/// closing paren).
///
/// A URL longer than [`MAX_DETECTED_URL_BYTES`] is left out.
#[must_use]
pub fn find_urls_bytes(bytes: &[u8]) -> Vec<UrlMatch> {
    let mut out = Vec::new();
    for m in URL_REGEX.find_iter(bytes) {
        let start = m.start();
        let raw_end = m.end();
        let end = trim_trailing(bytes, start, raw_end);
        if end > start && end - start <= MAX_DETECTED_URL_BYTES {
            out.push(UrlMatch {
                byte_start: start,
                byte_end: end,
                touches_buffer_end: raw_end == bytes.len(),
            });
        }
    }
    out
}

/// Strip trailing characters that are almost always sentence punctuation or
/// unbalanced closing brackets from a matched URL range.
///
/// Runs right-to-left and stops as soon as a character is kept. For `)`, `]`,
/// `}`, and `>`, the character is only stripped when there is no matching
/// opener earlier in the URL (heuristic: if an URL contains more closers of
/// that kind than openers, the trailing one is presumed extraneous).
fn trim_trailing(bytes: &[u8], start: usize, end: usize) -> usize {
    start + trimmed_len(end - start, |offset| bytes[start + offset])
}

/// The length left of a `len` byte match after [`trim_trailing`]'s rule, with
/// the match's bytes read through `byte_at`.
///
/// Terminal output chooses the match, and one match can span every row of the
/// window, so the work must stay linear in `len`: the brackets are counted once
/// and the counts follow the bytes that are stripped. Recounting for each
/// stripped closer lets a long run of `)` block the thread that owns the
/// emulator. Reading through `byte_at` lets the tests count the reads.
fn trimmed_len(len: usize, mut byte_at: impl FnMut(usize) -> u8) -> usize {
    let mut kept = len;
    // Counted when the first trailing closer is reached: most URLs have none.
    let mut balance: Option<BracketBalance> = None;
    while kept > 0 {
        let byte = byte_at(kept - 1);
        let strip = match byte {
            // Unconditional sentence punctuation and quote/backtick
            // characters that commonly wrap URLs in prose.
            b'.' | b',' | b';' | b':' | b'!' | b'?' | b'\'' | b'"' | b'`' => true,
            // Conditional closers: strip only when unbalanced.
            b')' | b']' | b'}' | b'>' => balance
                .get_or_insert_with(|| BracketBalance::of((0..kept).map(&mut byte_at)))
                .strip_closer(byte),
            _ => false,
        };
        if !strip {
            break;
        }
        kept -= 1;
    }
    kept
}

/// How many openers and closers of one bracket kind a match holds.
#[derive(Debug, Default)]
struct BracketCount {
    opens: usize,
    closes: usize,
}

/// The [`BracketCount`] of each bracket kind [`trimmed_len`] balances.
#[derive(Debug, Default)]
struct BracketBalance {
    round: BracketCount,
    square: BracketCount,
    curly: BracketCount,
    angle: BracketCount,
}

impl BracketBalance {
    /// Count the brackets in `bytes`.
    fn of(bytes: impl Iterator<Item = u8>) -> Self {
        let mut balance = Self::default();
        for byte in bytes {
            match byte {
                b'(' => balance.round.opens += 1,
                b')' => balance.round.closes += 1,
                b'[' => balance.square.opens += 1,
                b']' => balance.square.closes += 1,
                b'{' => balance.curly.opens += 1,
                b'}' => balance.curly.closes += 1,
                b'<' => balance.angle.opens += 1,
                b'>' => balance.angle.closes += 1,
                _ => {}
            }
        }
        balance
    }

    /// Whether the trailing `closer` is unbalanced and so is stripped. If it
    /// is, it no longer counts.
    const fn strip_closer(&mut self, closer: u8) -> bool {
        let count = match closer {
            b')' => &mut self.round,
            b']' => &mut self.square,
            b'}' => &mut self.curly,
            b'>' => &mut self.angle,
            _ => return false,
        };
        if count.closes > count.opens {
            count.closes -= 1;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detect(s: &str) -> Vec<&str> {
        find_urls_bytes(s.as_bytes())
            .into_iter()
            .map(|m| &s[m.byte_start..m.byte_end])
            .collect()
    }

    #[test]
    fn auto_detect_schemes_match_the_regex() {
        // `AUTO_DETECT_SCHEMES` is hand-synced with the regex alternation; a
        // scheme listed but not detected (or vice versa) fails here.
        for scheme in AUTO_DETECT_SCHEMES {
            let mut text = scheme.to_vec();
            text.extend_from_slice(b"x");
            let matches = find_urls_bytes(&text);
            assert_eq!(
                matches.len(),
                1,
                "{} is not detected",
                String::from_utf8_lossy(scheme)
            );
            assert_eq!(matches[0].byte_start, 0);
            assert_eq!(matches[0].byte_end, text.len());
        }
    }

    #[test]
    fn plain_https() {
        assert_eq!(detect("https://example.com"), vec!["https://example.com"]);
    }

    #[test]
    fn plain_http() {
        assert_eq!(detect("http://example.com"), vec!["http://example.com"]);
    }

    #[test]
    fn mailto() {
        assert_eq!(detect("mailto:foo@bar.com"), vec!["mailto:foo@bar.com"]);
    }

    #[test]
    fn file_url() {
        assert_eq!(detect("file:///etc/hosts"), vec!["file:///etc/hosts"]);
    }

    #[test]
    fn ftp_url() {
        assert_eq!(
            detect("ftp://ftp.example.com/x"),
            vec!["ftp://ftp.example.com/x"]
        );
    }

    #[test]
    fn strips_trailing_period() {
        assert_eq!(
            detect("see https://example.com."),
            vec!["https://example.com"]
        );
    }

    #[test]
    fn strips_trailing_comma_and_semicolon() {
        assert_eq!(detect("a https://x.com, b"), vec!["https://x.com"]);
        assert_eq!(detect("a https://x.com; b"), vec!["https://x.com"]);
    }

    #[test]
    fn strips_unbalanced_closing_paren() {
        assert_eq!(
            detect("(see https://example.com)"),
            vec!["https://example.com"]
        );
    }

    #[test]
    fn keeps_balanced_closing_paren() {
        // Wikipedia-style URL with parens in the path.
        assert_eq!(
            detect("https://en.wikipedia.org/wiki/Foo_(bar)"),
            vec!["https://en.wikipedia.org/wiki/Foo_(bar)"]
        );
    }

    #[test]
    fn terminates_on_whitespace() {
        assert_eq!(
            detect("https://example.com and more"),
            vec!["https://example.com"]
        );
    }

    #[test]
    fn terminates_on_control_char() {
        let s = b"https://example.com\x1b[0m trailing";
        let ranges = find_urls_bytes(s);
        assert_eq!(ranges.len(), 1);
        assert_eq!(
            &s[ranges[0].byte_start..ranges[0].byte_end],
            b"https://example.com"
        );
    }

    #[test]
    fn two_urls_on_one_line() {
        assert_eq!(
            detect("see https://a.com and https://b.com for info"),
            vec!["https://a.com", "https://b.com"]
        );
    }

    #[test]
    fn url_with_query_and_fragment() {
        assert_eq!(
            detect("https://example.com/path?q=1&x=2#frag"),
            vec!["https://example.com/path?q=1&x=2#frag"]
        );
    }

    #[test]
    fn empty_input() {
        assert_eq!(detect(""), [] as [&str; 0]);
    }

    #[test]
    fn no_url_input() {
        assert_eq!(detect("just a plain sentence"), [] as [&str; 0]);
    }

    #[test]
    fn strips_multiple_trailing() {
        assert_eq!(detect("see https://x.com.,;"), vec!["https://x.com"]);
    }

    #[test]
    fn scheme_only_is_dropped() {
        // `https://` alone has nothing after the slashes, regex requires at
        // least one non-whitespace byte → no match.
        assert_eq!(detect("https:// is not a url"), [] as [&str; 0]);
    }

    #[test]
    fn touches_buffer_end_true_when_match_reaches_end_of_bytes() {
        let s = "https://example.com";
        let ranges = find_urls_bytes(s.as_bytes());
        assert_eq!(ranges.len(), 1);
        assert!(
            ranges[0].touches_buffer_end,
            "the match is the last thing in the buffer, so it must touch the end"
        );
    }

    #[test]
    fn touches_buffer_end_false_when_followed_by_more_text() {
        let s = "https://example.com and more";
        let ranges = find_urls_bytes(s.as_bytes());
        assert_eq!(ranges.len(), 1);
        assert!(
            !ranges[0].touches_buffer_end,
            "the match ends before trailing prose, so it must not touch the end"
        );
    }

    #[test]
    fn touches_buffer_end_true_even_when_trailing_punctuation_is_trimmed() {
        // The raw regex match ("https://example.com.") reaches the buffer
        // end even though the reported (trimmed) range does not include the
        // trailing '.'. `touches_buffer_end` must reflect the *raw* match.
        let s = "see https://example.com.";
        let ranges = find_urls_bytes(s.as_bytes());
        assert_eq!(ranges.len(), 1);
        assert_eq!(
            &s[ranges[0].byte_start..ranges[0].byte_end],
            "https://example.com"
        );
        assert!(
            ranges[0].touches_buffer_end,
            "trailing-punctuation trimming must not affect touches_buffer_end"
        );
    }

    #[test]
    fn row_tail_partial_scheme_detects_each_scheme() {
        assert!(row_tail_could_be_wrapped_scheme(b"see htt"));
        assert!(row_tail_could_be_wrapped_scheme(b"see https:"));
        assert!(row_tail_could_be_wrapped_scheme(b"see ftp"));
        assert!(row_tail_could_be_wrapped_scheme(b"see ftp:/"));
        assert!(row_tail_could_be_wrapped_scheme(b"see fil"));
        assert!(row_tail_could_be_wrapped_scheme(b"see file:/"));
        assert!(row_tail_could_be_wrapped_scheme(b"see mai"));
        assert!(row_tail_could_be_wrapped_scheme(b"see mailto"));
    }

    #[test]
    fn row_tail_partial_scheme_ignores_full_scheme() {
        // A *complete* scheme is not this helper's job — `find_urls_bytes`
        // already matches it and `UrlMatch::touches_buffer_end` covers the
        // continuation signal for that case.
        assert!(!row_tail_could_be_wrapped_scheme(b"see https://"));
        assert!(!row_tail_could_be_wrapped_scheme(b"see mailto:"));
    }

    #[test]
    fn row_tail_partial_scheme_ignores_short_or_unrelated_endings() {
        assert!(!row_tail_could_be_wrapped_scheme(b"the light"));
        assert!(!row_tail_could_be_wrapped_scheme(b"a gift"));
        assert!(!row_tail_could_be_wrapped_scheme(b""));
        assert!(!row_tail_could_be_wrapped_scheme(b"just prose"));
    }

    /// Whether `url` holds more `close` than `open` bytes, by walking all of it.
    fn unbalanced(url: &[u8], open: u8, close: u8) -> bool {
        let mut opens = 0_usize;
        let mut closes = 0_usize;
        for &byte in url {
            if byte == open {
                opens += 1;
            } else if byte == close {
                closes += 1;
            }
        }
        closes > opens
    }

    /// The trimming rule with the brackets recounted for every closer: too slow
    /// to ship, simple enough to be the reference.
    fn trimmed_len_by_recounting(url: &[u8]) -> usize {
        let mut kept = url.len();
        while kept > 0 {
            let left = &url[..kept];
            let strip = match url[kept - 1] {
                b'.' | b',' | b';' | b':' | b'!' | b'?' | b'\'' | b'"' | b'`' => true,
                b')' => unbalanced(left, b'(', b')'),
                b']' => unbalanced(left, b'[', b']'),
                b'}' => unbalanced(left, b'{', b'}'),
                b'>' => unbalanced(left, b'<', b'>'),
                _ => false,
            };
            if !strip {
                break;
            }
            kept -= 1;
        }
        kept
    }

    #[test]
    fn trimming_matches_the_recounting_reference_for_every_short_tail() {
        // Every string of up to five bytes over the four bracket pairs, one
        // punctuation byte and one ordinary byte.
        const ALPHABET: &[u8] = b"()[]{}<>.a";
        let mut tails: Vec<Vec<u8>> = vec![Vec::new()];
        for _ in 0..5 {
            for tail in &tails {
                assert_eq!(
                    trim_trailing(tail, 0, tail.len()),
                    trimmed_len_by_recounting(tail),
                    "{}",
                    String::from_utf8_lossy(tail)
                );
            }
            tails = tails
                .iter()
                .flat_map(|tail| {
                    ALPHABET.iter().map(move |&byte| {
                        let mut longer = tail.clone();
                        longer.push(byte);
                        longer
                    })
                })
                .collect();
        }
        for tail in &tails {
            assert_eq!(
                trim_trailing(tail, 0, tail.len()),
                trimmed_len_by_recounting(tail),
                "{}",
                String::from_utf8_lossy(tail)
            );
        }
    }

    #[test]
    fn trimming_reads_each_byte_a_bounded_number_of_times() {
        // Work is counted in bytes read, not time. Recounting the brackets for
        // each stripped closer reads about `len * len / 2` bytes here, some
        // five thousand times the limit.
        const LEN: usize = 20_000;
        for tail in [
            &b")"[..],
            b"]",
            b"}",
            b">",
            b".",
            b")]}>",
            b").",
            b"()",
            b"(",
        ] {
            let url: Vec<u8> = b"https://x"
                .iter()
                .chain(tail.iter().cycle())
                .copied()
                .take(LEN)
                .collect();
            let mut reads = 0_usize;
            trimmed_len(url.len(), |offset| {
                reads += 1;
                url[offset]
            });
            assert!(
                reads <= 2 * LEN,
                "{reads} reads for {LEN} bytes ending in repeated {}",
                String::from_utf8_lossy(tail)
            );
        }
    }

    #[test]
    fn a_long_run_of_unbalanced_closers_is_stripped_whole() {
        let text = format!("https://example.com/a_(b){}", ")".repeat(10_000));
        assert_eq!(detect(&text), vec!["https://example.com/a_(b)"]);
    }
}
