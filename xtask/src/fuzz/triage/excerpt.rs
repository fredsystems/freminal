// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Quoting the useful part of a fuzz process's output.
//!
//! The output comes from a process fed fuzzer-chosen input, so it is untrusted
//! text that ends up in a markdown report. Everything here is pure: the text is
//! cleaned of escape sequences and control characters, cut to a bounded
//! excerpt, and wrapped in a code fence that the text itself cannot close.

use super::paths::PathRedaction;

/// The most lines an excerpt keeps.
pub(super) const MAX_EXCERPT_LINES: usize = 80;

/// The most bytes an excerpt keeps (before the truncation note).
pub(super) const MAX_EXCERPT_BYTES: usize = 6000;

/// How many closing lines to quote when the output shows no panic or error.
const TAIL_LINES: usize = 40;

/// The text a Rust panic message line contains.
const PANIC_MARKER: &str = " panicked at ";

/// The line libFuzzer prints after a crash, ending the Rust panic report.
const LIBFUZZER_ERROR_MARKER: &str = "ERROR: libFuzzer";

/// Other error lines that start a report worth quoting.
const ERROR_MARKERS: [&str; 3] = [
    LIBFUZZER_ERROR_MARKER,
    "ERROR: AddressSanitizer",
    "ERROR: LeakSanitizer",
];

/// What an excerpt starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExcerptKind {
    /// A Rust panic message and its backtrace.
    Panic,
    /// A libFuzzer or sanitizer `ERROR:` block.
    ErrorBlock,
    /// Nothing recognisable: the last lines.
    Tail,
}

/// A bounded piece of an output, already clean enough to put in a fence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Excerpt {
    /// What the excerpt starts from.
    pub(super) kind: ExcerptKind,
    /// The text, including a final truncation note when it was cut.
    pub(super) text: String,
}

/// Characters that are not control characters but still change how text is
/// laid out or hide it: every Unicode format character (general category
/// `Cf`), and the combining grapheme joiner, which is invisible too.
///
/// The ranges are the `Cf` entries of Unicode's `DerivedGeneralCategory.txt`
/// (Unicode 16.0). It is written out by hand because the text is untrusted and
/// the set is small and has been stable for years; a character added to `Cf`
/// later would show through until the table is extended.
const fn is_invisible_format(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061C}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0001}'
            | '\u{E0020}'..='\u{E007F}'
    )
}

/// Remove the rest of an ANSI escape sequence whose `ESC` was just consumed.
fn skip_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    match chars.peek() {
        // CSI: parameter and intermediate bytes, then one final byte.
        Some('[') => {
            chars.next();
            while let Some(&next) = chars.peek() {
                if ('\u{40}'..='\u{7e}').contains(&next) {
                    chars.next();
                    break;
                }
                if ('\u{20}'..='\u{3f}').contains(&next) {
                    chars.next();
                } else {
                    break;
                }
            }
        }
        // OSC: up to BEL or `ESC \`; an unterminated one ends at the line.
        Some(']') => {
            chars.next();
            while let Some(&next) = chars.peek() {
                if next == '\n' {
                    break;
                }
                chars.next();
                if next == '\u{7}' {
                    break;
                }
                if next == '\u{1b}' {
                    if chars.peek() == Some(&'\\') {
                        chars.next();
                    }
                    break;
                }
            }
        }
        // Any other escape is the introducer and one more character.
        Some(&other) if other != '\n' => {
            chars.next();
        }
        _ => {}
    }
}

/// Make `raw` safe to quote: ANSI escape sequences removed, and every control
/// character except `\n` and `\t` dropped, along with invisible formatting
/// characters.
pub(super) fn sanitize(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            skip_escape(&mut chars);
        } else if c == '\n' || c == '\t' || !(c.is_control() || is_invisible_format(c)) {
            out.push(c);
        }
    }
    out
}

/// The part of `lines` worth quoting, and what kind of part it is.
fn select<'a>(lines: &'a [&'a str]) -> (ExcerptKind, &'a [&'a str]) {
    if let Some(start) = lines.iter().position(|line| line.contains(PANIC_MARKER)) {
        let after = start + 1;
        let end = lines
            .get(after..)
            .unwrap_or_default()
            .iter()
            .position(|line| line.contains(LIBFUZZER_ERROR_MARKER))
            .map_or(lines.len(), |offset| after + offset + 1);
        return (
            ExcerptKind::Panic,
            lines.get(start..end).unwrap_or_default(),
        );
    }
    if let Some(start) = lines
        .iter()
        .position(|line| ERROR_MARKERS.iter().any(|marker| line.contains(marker)))
    {
        return (
            ExcerptKind::ErrorBlock,
            lines.get(start..).unwrap_or_default(),
        );
    }
    let start = lines.len().saturating_sub(TAIL_LINES);
    (ExcerptKind::Tail, lines.get(start..).unwrap_or_default())
}

/// The longest prefix of `text`, at most `max` bytes, that ends on a character
/// boundary.
fn prefix_within(text: &str, max: usize) -> &str {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or_default()
}

/// Cut `region` to the line and byte caps, adding a note naming `full_log`
/// when anything was left out.
fn cap(region: &[&str], full_log: &str) -> String {
    let total = region.len();
    let kept = region.get(..total.min(MAX_EXCERPT_LINES)).unwrap_or(region);
    let joined = kept.join("\n");
    let body = prefix_within(&joined, MAX_EXCERPT_BYTES);
    let cut_inside_text = body.len() < joined.len();
    let shown = if cut_inside_text {
        body.matches('\n').count() + 1
    } else {
        kept.len()
    };
    let omitted = total.saturating_sub(shown);
    let note = if omitted > 0 {
        format!(
            "[excerpt truncated: {omitted} more line(s) not shown; the full log is {full_log} \
             in the run's artifact]"
        )
    } else if cut_inside_text {
        format!(
            "[excerpt truncated: the last line is cut short; the full log is {full_log} in the \
             run's artifact]"
        )
    } else {
        return body.to_owned();
    };
    [body, note.as_str()].join("\n")
}

/// The excerpt to quote from `log`, or `None` when it holds no text.
///
/// The first of these that the log has: a Rust panic message with its
/// backtrace (up to libFuzzer's own `ERROR:` line after it), the libFuzzer or
/// sanitizer `ERROR:` block, the last lines. It is cut to
/// [`MAX_EXCERPT_LINES`] lines and [`MAX_EXCERPT_BYTES`] bytes; `full_log`
/// names where the whole log is, for the note that says so. Directories that
/// `paths` lists are replaced before anything is cut.
pub(super) fn extract(log: &str, full_log: &str, paths: &PathRedaction) -> Option<Excerpt> {
    let clean = paths.apply(&sanitize(log));
    let text = clean.trim_end();
    if text.trim().is_empty() {
        return None;
    }
    let lines: Vec<&str> = text.lines().collect();
    let (kind, region) = select(&lines);
    Some(Excerpt {
        kind,
        text: cap(region, full_log),
    })
}

/// `text` as a fenced code block whose fence is longer than any run of
/// backticks in it, so nothing in the text can end the block early.
pub(super) fn fenced(text: &str) -> String {
    let mut longest = 0_usize;
    let mut run = 0_usize;
    for c in text.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    let fence = "`".repeat((longest + 1).max(3));
    format!("{fence}text\n{text}\n{fence}")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    const FULL: &str = "t/replay/x.log";

    const PANIC_LOG: &str = "INFO: Seed: 1\n\
        Running: /a/t/crash-1\n\
        \n\
        thread '<unnamed>' panicked at src/x.rs:1:2:\n\
        index out of bounds\n\
        stack backtrace:\n\
        \x20  0: rust_begin_unwind\n\
        \x20  1: demo::main\n\
        ==12== ERROR: libFuzzer: deadly signal\n\
        \x20   #0 0x1 (/bin+0x1)\n\
        \x20   #1 0x2 (/bin+0x2)\n\
        SUMMARY: libFuzzer: deadly signal\n";

    #[test]
    fn a_panic_is_quoted_with_its_backtrace_up_to_the_libfuzzer_error() {
        let excerpt = extract(PANIC_LOG, FULL, &PathRedaction::none()).unwrap();
        assert_eq!(excerpt.kind, ExcerptKind::Panic);
        assert_eq!(
            excerpt.text,
            "thread '<unnamed>' panicked at src/x.rs:1:2:\n\
             index out of bounds\n\
             stack backtrace:\n\
             \x20  0: rust_begin_unwind\n\
             \x20  1: demo::main\n\
             ==12== ERROR: libFuzzer: deadly signal"
        );
    }

    #[test]
    fn a_panic_without_a_libfuzzer_line_runs_to_the_end() {
        let log = "noise\nthread 'main' panicked at a.rs:1:1:\nboom\nstack backtrace:\n 0: f\n";
        let excerpt = extract(log, FULL, &PathRedaction::none()).unwrap();
        assert_eq!(excerpt.kind, ExcerptKind::Panic);
        assert_eq!(
            excerpt.text,
            "thread 'main' panicked at a.rs:1:1:\nboom\nstack backtrace:\n 0: f"
        );
    }

    #[test]
    fn a_libfuzzer_error_before_a_panic_does_not_end_the_panic_early() {
        // Only an `ERROR:` line *after* the panic line ends it.
        let log = "==1== ERROR: libFuzzer: earlier\nthread 't' panicked at a.rs:1:1:\nboom\n";
        let excerpt = extract(log, FULL, &PathRedaction::none()).unwrap();
        assert_eq!(excerpt.kind, ExcerptKind::Panic);
        assert!(excerpt.text.ends_with("boom"), "{}", excerpt.text);
    }

    #[test]
    fn without_a_panic_the_error_block_is_quoted() {
        for marker in [
            "==1== ERROR: libFuzzer: out-of-memory (used: 3000Mb; limit: 2048Mb)",
            "==1==ERROR: AddressSanitizer: heap-buffer-overflow on address 0x1",
            "==1==ERROR: LeakSanitizer: detected memory leaks",
        ] {
            let log = format!("INFO: x\nRunning: /a\n{marker}\n    #0 0x1 in f\nSUMMARY: x\n");
            let excerpt = extract(&log, FULL, &PathRedaction::none()).unwrap();
            assert_eq!(excerpt.kind, ExcerptKind::ErrorBlock, "{marker}");
            assert_eq!(
                excerpt.text,
                format!("{marker}\n    #0 0x1 in f\nSUMMARY: x"),
                "{marker}"
            );
        }
    }

    #[test]
    fn without_either_the_last_lines_are_quoted() {
        let log: String = (1..=100).fold(String::new(), |mut log, n| {
            log.push_str("line ");
            log.push_str(&n.to_string());
            log.push('\n');
            log
        });
        let excerpt = extract(&log, FULL, &PathRedaction::none()).unwrap();
        assert_eq!(excerpt.kind, ExcerptKind::Tail);
        let lines: Vec<&str> = excerpt.text.lines().collect();
        assert_eq!(lines.len(), 40);
        assert_eq!(lines[0], "line 61");
        assert_eq!(lines[39], "line 100");

        let short = extract("one\ntwo\n\n\n", FULL, &PathRedaction::none()).unwrap();
        assert_eq!(short.text, "one\ntwo");
    }

    #[test]
    fn a_blank_log_has_no_excerpt() {
        assert_eq!(extract("", FULL, &PathRedaction::none()), None);
        assert_eq!(extract("  \n\t\n", FULL, &PathRedaction::none()), None);
        assert_eq!(
            extract("\u{1b}[0m\u{7}\u{0}", FULL, &PathRedaction::none()),
            None
        );
    }

    #[test]
    fn a_long_excerpt_is_cut_to_the_line_cap_and_says_so() {
        let mut log = String::from("thread 't' panicked at a.rs:1:1:\n");
        for n in 0..200 {
            log.push_str("frame ");
            log.push_str(&n.to_string());
            log.push('\n');
        }
        let excerpt = extract(&log, FULL, &PathRedaction::none()).unwrap();
        let lines: Vec<&str> = excerpt.text.lines().collect();
        // 80 quoted lines plus the note.
        assert_eq!(lines.len(), MAX_EXCERPT_LINES + 1);
        assert_eq!(lines[MAX_EXCERPT_LINES - 1], "frame 78");
        let note = lines[MAX_EXCERPT_LINES];
        assert!(note.contains("121 more line(s)"), "{note}");
        assert!(note.contains(FULL), "{note}");
    }

    #[test]
    fn a_long_excerpt_is_cut_to_the_byte_cap_on_a_character_boundary() {
        let mut log = String::from("thread 't' panicked at a.rs:1:1:\n");
        for _ in 0..40 {
            log.push_str(&"é".repeat(100));
            log.push('\n');
        }
        let excerpt = extract(&log, FULL, &PathRedaction::none()).unwrap();
        let (body, note) = excerpt.text.rsplit_once("\n[excerpt truncated").unwrap();
        assert!(body.len() <= MAX_EXCERPT_BYTES, "{}", body.len());
        assert!(note.contains("more line(s) not shown"), "{note}");
        assert!(body.chars().all(|c| c != '\u{FFFD}'));
    }

    #[test]
    fn one_huge_line_is_cut_and_the_note_says_the_line_is_cut_short() {
        let log = format!("thread 't' panicked at a.rs:1:1:\n{}\n", "x".repeat(50_000));
        let excerpt = extract(&log, FULL, &PathRedaction::none()).unwrap();
        assert!(excerpt.text.len() < MAX_EXCERPT_BYTES + 300);
        assert!(
            excerpt.text.contains("the last line is cut short"),
            "{}",
            excerpt.text
        );
    }

    #[test]
    fn a_log_within_the_caps_has_no_note() {
        let excerpt = extract(PANIC_LOG, FULL, &PathRedaction::none()).unwrap();
        assert!(!excerpt.text.contains("truncated"));
    }

    #[test]
    fn ansi_sequences_and_control_characters_are_removed() {
        assert_eq!(
            sanitize(
                "\u{1b}[1;31mred\u{1b}[0m \u{1b}]0;title\u{7}ok \u{1b}]8;;http://x\u{1b}\\link"
            ),
            "red ok link"
        );
        assert_eq!(sanitize("a\u{0}b\u{7}c\rd\u{8}e\u{7f}f\u{9b}g"), "abcdefg");
        assert_eq!(sanitize("tab\there\nnext"), "tab\there\nnext");
        // A bare escape, a two-character escape and unterminated sequences
        // never swallow the following line.
        assert_eq!(sanitize("a\u{1b}"), "a");
        assert_eq!(sanitize("a\u{1b}cb"), "ab");
        assert_eq!(sanitize("a\u{1b}[31\nnext"), "a\nnext");
        assert_eq!(sanitize("a\u{1b}]0;title\nnext"), "a\nnext");
        assert_eq!(sanitize("a\u{1b}\nnext"), "a\nnext");
    }

    #[test]
    fn invisible_and_bidirectional_characters_are_removed() {
        assert_eq!(sanitize("a\u{202e}b\u{200b}c\u{2066}d\u{feff}e"), "abcde");
        assert_eq!(sanitize("é日本"), "é日本");
    }

    #[test]
    fn every_format_character_is_removed_and_its_neighbours_are_kept() {
        // Both ends of every `Cf` range, and the combining grapheme joiner.
        let hidden = [
            '\u{00AD}',
            '\u{034F}',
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
            '\u{200F}',
            '\u{202A}',
            '\u{202E}',
            '\u{2060}',
            '\u{2064}',
            '\u{2066}',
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
            '\u{E007F}',
        ];
        for c in hidden {
            assert_eq!(sanitize(&format!("a{c}b")), "ab", "U+{:04X}", u32::from(c));
        }
        // Just outside the ranges: ordinary text, spaces and unassigned points.
        for c in [
            '\u{00AC}',
            '\u{00AE}',
            '\u{0606}',
            '\u{200A}',
            '\u{2029}',
            '\u{2065}',
            '\u{2070}',
            '\u{FEFE}',
            '\u{FFF8}',
            '\u{FFFC}',
            '\u{E0000}',
            '\u{E0080}',
        ] {
            assert_eq!(
                sanitize(&format!("a{c}b")),
                format!("a{c}b"),
                "U+{:04X}",
                u32::from(c)
            );
        }
        // Tab and newline are controls, not format characters, and stay.
        assert_eq!(sanitize("a\tb\nc"), "a\tb\nc");
    }

    #[test]
    fn the_repository_and_home_directories_are_replaced_in_a_quoted_excerpt() {
        let paths = PathRedaction::new(
            Path::new("/home/runner/work/freminal"),
            Some(Path::new("/home/runner")),
        );
        let log = "thread 't' panicked at /home/runner/work/freminal/src/x.rs:1:2:\n\
                   boom\n   0: /home/runner/.cargo/registry/y.rs:3\n";
        let excerpt = extract(log, FULL, &paths).unwrap();
        assert_eq!(
            excerpt.text,
            "thread 't' panicked at <repo>/src/x.rs:1:2:\nboom\n   0: ~/.cargo/registry/y.rs:3"
        );
    }

    #[test]
    fn the_artifact_directory_in_a_worker_log_error_block_is_replaced() {
        let paths = PathRedaction::new(
            Path::new("/home/runner/work/freminal"),
            Some(Path::new("/home/runner")),
        )
        .with(
            Some(Path::new("/home/runner/work/_temp/fuzz-artifacts")),
            crate::fuzz::triage::paths::ARTIFACTS_PLACEHOLDER,
        )
        .with(
            Some(Path::new("/home/runner/work/_temp")),
            crate::fuzz::triage::paths::TMP_PLACEHOLDER,
        );
        let log = "INFO: x\n\
                   ==1== ERROR: libFuzzer: timeout\n\
                   artifact_prefix='/home/runner/work/_temp/fuzz-artifacts/t/'; \
                   Test unit written to /home/runner/work/_temp/fuzz-artifacts/t/slow-1\n\
                   scratch /home/runner/work/_temp/other\n";
        let excerpt = extract(log, FULL, &paths).unwrap();
        assert_eq!(excerpt.kind, ExcerptKind::ErrorBlock);
        assert_eq!(
            excerpt.text,
            "==1== ERROR: libFuzzer: timeout\n\
             artifact_prefix='<artifacts>/t/'; Test unit written to <artifacts>/t/slow-1\n\
             scratch <tmp>/other"
        );
    }

    #[test]
    fn escapes_do_not_hide_a_panic_marker_from_the_search() {
        let log = "x\nthread 't' \u{1b}[1mpanicked at\u{1b}[0m a.rs:1:1:\nboom\n";
        assert_eq!(
            extract(log, FULL, &PathRedaction::none()).unwrap().kind,
            ExcerptKind::Panic
        );
    }

    #[test]
    fn the_fence_is_longer_than_any_backtick_run_and_at_least_three() {
        assert_eq!(fenced("plain"), "```text\nplain\n```");
        assert_eq!(fenced("a ` b `` c"), "```text\na ` b `` c\n```");
        assert_eq!(fenced("x ``` y"), "````text\nx ``` y\n````");
        let nasty = format!("```\n{}\n# heading", "`".repeat(7));
        let block = fenced(&nasty);
        assert!(
            block.starts_with(&format!("{}text\n", "`".repeat(8))),
            "{block}"
        );
        assert!(block.ends_with(&format!("\n{}", "`".repeat(8))), "{block}");
    }
}
