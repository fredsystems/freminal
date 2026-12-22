// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The rules for text that is published to readers: no reference to an
//! internal planning document and no stray HTML tag.
//!
//! The changelog and the escape-sequence reference both publish free text
//! written in Markdown, so both apply the same checks. The checks are pure
//! functions over a string; [`PublishedText`] holds the compiled patterns.

use regex::Regex;

/// Patterns that mark text as referring to the project's own planning
/// documents, which readers of published text cannot see: a task number (`Task 5`
/// or `Tasks 118`), a subtask number such as `148.4` or `137.26b`, a cleanup
/// number such as `126.C1`, a plan document name and the master plan.
///
/// A subtask number has three digits before the dot, which is what keeps
/// `Ubuntu 24.04` and `18.4 ms` out; a cleanup number may have two. Those two
/// patterns are [`VersionNumbers::Exempt`], because the digits of a dotted
/// version such as `0.13.2` look like a subtask number; the others are
/// [`VersionNumbers::Checked`], so `Task 5.1` is still a task reference.
pub const INTERNAL_REFERENCE_PATTERNS: [(&str, VersionNumbers); 5] = [
    (r"\bTasks?\s+\d", VersionNumbers::Checked),
    (r"\b[1-9]\d{2}\.\d+[a-z]?\b", VersionNumbers::Exempt),
    (r"\b\d{2,3}\.C\d+\b", VersionNumbers::Exempt),
    (r"PLAN_", VersionNumbers::Checked),
    (r"MASTER_PLAN", VersionNumbers::Checked),
];

/// Whether a match of an internal-reference pattern that lies inside a dotted
/// version number is ignored.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VersionNumbers {
    /// A match inside a dotted version number is not a reference.
    Exempt,
    /// A match is a reference wherever it is.
    Checked,
}

/// The compiled internal-reference patterns, built once per run.
#[derive(Debug)]
pub struct PublishedText {
    internal_references: Vec<(Regex, VersionNumbers)>,
}

impl PublishedText {
    /// Compile every pattern.
    ///
    /// # Errors
    ///
    /// Returns the regex error when a pattern constant does not compile.
    pub fn new() -> Result<Self, regex::Error> {
        Ok(Self {
            internal_references: INTERNAL_REFERENCE_PATTERNS
                .iter()
                .map(|&(pattern, version_numbers)| {
                    Regex::new(pattern).map(|regex| (regex, version_numbers))
                })
                .collect::<Result<_, _>>()?,
        })
    }
}

/// The rules for every free-text field that is published: no reference to an internal planning document and
/// no HTML tag. `field` is the field's name, for the messages.
#[must_use]
pub fn text_problems(field: &str, text: &str, published: &PublishedText) -> Vec<String> {
    let mut problems = internal_reference_problems(field, text, published);
    problems.extend(html_tag_problem(field, text));
    problems
}

/// A message for each internal reference found in `text`, the value of the
/// field called `field`.
#[must_use]
pub fn internal_reference_problems(
    field: &str,
    text: &str,
    published: &PublishedText,
) -> Vec<String> {
    published
        .internal_references
        .iter()
        .filter_map(|(pattern, version_numbers)| {
            pattern.find_iter(text).find(|found| {
                *version_numbers == VersionNumbers::Checked
                    || !is_inside_version_number(text, found.start(), found.end())
            })
        })
        .map(|found| {
            format!(
                "`{field}` refers to an internal planning document ({:?}); \
                 published text must not",
                found.as_str()
            )
        })
        .collect()
}

/// A message when `text`, the value of the field called `field`, holds
/// something an HTML parser would read as a tag, or `None` when it does not.
///
/// A tag starts with a `<` followed by an ASCII letter, `/` or `!`. Text inside
/// a fenced code block or an inline code span is not looked at, since Markdown
/// shows it as it is; a `<` followed by anything else, as in `a < b` or `->`,
/// is plain text.
#[must_use]
pub fn html_tag_problem(field: &str, text: &str) -> Option<String> {
    let prose = without_fenced_code(text);
    let found = tag_start_outside_code_spans(&prose)?;
    let shown: String = prose[found..].chars().take(12).collect();
    Some(format!(
        "`{field}` contains what looks like an HTML tag ({shown:?}); \
         wrap it in backticks"
    ))
}

/// `text` without the lines of its fenced code blocks. A fence is a line
/// opening with at most three spaces and then three or more backticks or
/// tildes, closed by such a line of the same character at least as long with
/// nothing after it; an unclosed fence runs to the end of the text. The text
/// after a backtick opener cannot hold a backtick, so a line such as
/// ```` ```<b>``` then <i> ```` is inline code followed by prose.
fn without_fenced_code(text: &str) -> String {
    let mut kept = Vec::new();
    let mut open: Option<(char, usize)> = None;
    for line in text.lines() {
        let indent = line.len() - line.trim_start_matches(' ').len();
        let rest = &line[indent..];
        let fence = if indent <= MAX_FENCE_INDENT {
            fence_run(rest)
        } else {
            None
        };
        match (open, fence) {
            (None, Some((mark, run))) => {
                if mark == '~' || !rest[run..].contains('`') {
                    open = Some((mark, run));
                } else {
                    kept.push(line);
                }
            }
            (Some((mark, length)), Some((found, run)))
                if found == mark && run >= length && rest.trim_end().len() == run =>
            {
                open = None;
            }
            (None, None) => kept.push(line),
            (Some(_), _) => {}
        }
    }
    kept.join("\n")
}

/// The most spaces a fence line may start with; a line indented further is
/// part of an indented code block or of a paragraph, not a fence.
const MAX_FENCE_INDENT: usize = 3;

/// The character and length of the run of three or more backticks or tildes
/// that `line` starts with, or `None` when it does not start with one.
fn fence_run(line: &str) -> Option<(char, usize)> {
    let mark = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let run = line.chars().take_while(|&c| c == mark).count();
    (run >= 3).then_some((mark, run))
}

/// The byte offset of the first `<` that starts an HTML tag in `text` and is
/// not inside an inline code span. A code span opens with a run of backticks
/// and closes at the next run of exactly the same length; a run with no
/// partner is literal text.
fn tag_start_outside_code_spans(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'`' => {
                let length = bytes[index..].iter().take_while(|&&b| b == b'`').count();
                index = closing_backticks(bytes, index + length, length).unwrap_or(index + length);
            }
            b'<' => {
                let next = bytes.get(index + 1)?;
                if next.is_ascii_alphabetic() || matches!(next, b'/' | b'!') {
                    return Some(index);
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    None
}

/// The offset just past the next run of exactly `length` backticks at or after
/// `from`, or `None` when there is none.
fn closing_backticks(bytes: &[u8], from: usize, length: usize) -> Option<usize> {
    let mut index = from;
    while index < bytes.len() {
        if bytes[index] == b'`' {
            let run = bytes[index..].iter().take_while(|&&b| b == b'`').count();
            if run == length {
                return Some(index + run);
            }
            index += run;
        } else {
            index += 1;
        }
    }
    None
}

/// Whether `text[start..end]` is part of a dotted version number such as
/// `0.13.2` or `10.2.1`: preceded by a digit or a dot, or followed by a dot and
/// a digit. A subtask number such as `148.4` matches the same pattern as the
/// `13.2` inside `0.13.2`, and only its surroundings tell them apart.
fn is_inside_version_number(text: &str, start: usize, end: usize) -> bool {
    let before = text[..start].chars().next_back();
    let mut after = text[end..].chars();
    let preceded = before.is_some_and(|c| c == '.' || c.is_ascii_digit());
    let followed = after.next() == Some('.') && after.next().is_some_and(|c| c.is_ascii_digit());
    preceded || followed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patterns() -> PublishedText {
        PublishedText::new().unwrap()
    }

    fn assert_empty<T: std::fmt::Debug>(items: &[T]) {
        assert!(items.is_empty(), "expected nothing, found {items:?}");
    }

    #[test]
    fn each_internal_reference_pattern_matches_what_it_should() {
        let patterns = patterns();
        for bad in [
            "Task 148 did it",
            "task is not matched but Task\t7 is",
            "Tasks 118–125 landed",
            "subtask 148.4 landed",
            "see 126.C1",
            "see 75.C3",
            "cleanup 137.26b",
            "in 0.13.2, from 148.4",
            "listed in PLAN_VERSION_999_9.md",
            "see MASTER_PLAN",
            "See Task 5.1.",
            "Task 5.1",
        ] {
            assert_eq!(
                internal_reference_problems("summary", bad, &patterns).len(),
                1,
                "{bad}"
            );
        }
    }

    #[test]
    fn ordinary_text_is_not_an_internal_reference() {
        let patterns = patterns();
        for good in [
            "The task bar is gone.",
            "Task force.",
            "Task list",
            "Version 1.5 of the protocol.",
            "Matches xterm 4.2.",
            "Uses 3.14 as a value.",
            "A plan to be made.",
            "Fixes #148.",
            "New in 0.13.2.",
            "Since v0.13.1, and again in 10.2.1.",
            "Unicode 15.1 widths.",
            "Tested on macOS 14.4 and Ubuntu 24.04.",
            "Drops from 18.4 ms to 6.1 ms.",
            "Needs version 1.100.1 or newer.",
        ] {
            let problems = internal_reference_problems("summary", good, &patterns);
            assert!(problems.is_empty(), "{good}: {problems:?}");
        }
    }

    #[test]
    fn a_tag_start_is_a_letter_a_slash_or_a_bang() {
        for bad in ["a <b> c", "a </b> c", "a <!-- c --> d", "<p>"] {
            assert!(html_tag_problem("details", bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn a_less_than_sign_that_is_not_a_tag_is_text() {
        for good in [
            "The arrow -> and => are fine.",
            "When a < b the value is clamped.",
            "a <= b, 1<2, and a trailing <",
            "A pipe <| is not a tag.",
            "Done <3",
        ] {
            assert_eq!(html_tag_problem("details", good), None, "{good}");
        }
    }

    #[test]
    fn a_tag_inside_code_is_not_a_problem() {
        for good in [
            "Type `<b>` to see it.",
            "Use ``a <b> with ` inside`` here.",
            "Text\n\n```html\n<div>\n</div>\n```\n\nmore text",
            "~~~\n<div>\n~~~\nafter",
            "  ```text\n  <kbd>\n  ```",
            "An unclosed fence hides the rest:\n```\n<div>",
            "`one` and `<two>` and `three`",
            // A closing fence has no text after it, so this one stays open.
            "```\ncode\n``` not a close fence\n<div>",
        ] {
            assert_eq!(html_tag_problem("details", good), None, "{good}");
        }
    }

    #[test]
    fn a_fence_is_indented_by_at_most_three_spaces() {
        for bad in [
            "    ~~~\n\n<b>text</b>",
            "    ```\n<b>text</b>",
            "\t```\n<b>",
        ] {
            assert!(html_tag_problem("details", bad).is_some(), "{bad}");
        }
        assert_eq!(
            html_tag_problem("details", "   ```\n<b>text</b>\n   ```"),
            None
        );
    }

    #[test]
    fn a_backtick_fence_cannot_have_a_backtick_in_its_info_string() {
        let message = html_tag_problem("details", "```<b>``` then <i>.").unwrap();
        assert!(message.contains("<i>"), "{message}");
        // A tilde fence may hold a backtick in its info string.
        assert_eq!(html_tag_problem("details", "~~~ a`b\n<div>\n~~~"), None);
    }

    #[test]
    fn a_tag_next_to_code_is_still_a_problem() {
        for bad in [
            "`code` then <b>",
            "<b> then `code`",
            "```\ncode\n```\n<div>",
            "An unpaired ` backtick and <b>",
            "A `` pair is not closed by ` one and <b>",
        ] {
            assert!(html_tag_problem("details", bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn the_tag_message_names_the_field_and_the_text() {
        let message = html_tag_problem("highlights", "See <details> for more.").unwrap();
        assert!(message.contains("`highlights`"), "{message}");
        assert!(message.contains("<details>"), "{message}");
    }

    #[test]
    fn text_problems_combine_both_rules() {
        let problems = text_problems("highlights", "Task 5 and <b>.", &patterns());
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert_empty(&text_problems("highlights", "Plain text.", &patterns()));
    }
}
