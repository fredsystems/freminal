//! The content the consumers are run over. Each shape is built at `N`, `2N`
//! and `4N`, and says what `N` counts, so that the state doubles with it.

use freminal_common::buffer_states::url::MAX_URL_BYTES;

/// The terminal's size in cells.
pub const COLUMNS: usize = 80;
pub const ROWS: usize = 24;

/// Cells of the link-length shape, which stays the same while its link grows.
const LINKED_CELLS: usize = 16_000;

/// Link of the link-cells shape, which stays the same while its cells grow.
const FIXED_LINK_BYTES: usize = MAX_URL_BYTES;

/// Whether the text is one soft-wrapped line or many lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// One logical line, which a consumer that works on lines reads whole.
    OneLine,
    /// Short lines, where a line is never more than a few rows.
    ManyLines,
}

/// One kind of content.
pub struct Shape {
    pub name: &'static str,
    /// The smallest `N`.
    pub base: usize,
    pub layout: Layout,
    /// The bytes a program sends for `N`.
    pub bytes: fn(usize) -> Vec<u8>,
    /// Bytes of link text stored once, whatever the cell count.
    pub link_bytes: fn(usize) -> usize,
}

const fn no_link(_: usize) -> usize {
    0
}

/// `text` repeated until `n` characters are written.
fn cycle(text: &str, n: usize) -> String {
    text.chars().cycle().take(n).collect()
}

fn after_url(tail: &str, n: usize) -> Vec<u8> {
    format!("http://a.b/{}", cycle(tail, n)).into_bytes()
}

/// `n` cells, each a different colour from the one before it.
fn styled(n: usize) -> String {
    // Seven colours, so that no two neighbours share one.
    ["1", "2", "3", "4", "5", "6", "7"]
        .iter()
        .cycle()
        .take(n)
        .flat_map(|colour| ["\x1b[3", colour, "mx"])
        .collect()
}

/// `n` styled cells inside an OSC 8 link of `link_bytes` bytes.
fn linked(link_bytes: usize, n: usize) -> Vec<u8> {
    const SCHEME: &str = "http://a.b/";
    let url = format!(
        "{SCHEME}{}",
        "p".repeat(link_bytes.saturating_sub(SCHEME.len()))
    );
    format!("\x1b]8;;{url}\x1b\\{}\x1b]8;;\x1b\\\x1b[0m", styled(n)).into_bytes()
}

/// `text` as one link.
fn one_link(text: &str) -> Vec<u8> {
    format!("\x1b]8;;http://a.b/\x1b\\{text}\x1b]8;;\x1b\\").into_bytes()
}

/// `n` OSC 133 command blocks, each a prompt, a command and a line of output.
fn command_blocks(n: usize) -> Vec<u8> {
    "\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\ls\r\n\x1b]133;C\x1b\\out\r\n\x1b]133;D;0\x1b\\"
        .repeat(n)
        .into_bytes()
}

pub const SHAPES: &[Shape] = &[
    Shape {
        name: "letters in one wrapped line (N letters)",
        base: 16_000,
        layout: Layout::OneLine,
        bytes: |n| cycle("abcdefghij", n).into_bytes(),
        link_bytes: no_link,
    },
    Shape {
        name: "URL closers after a URL (N closers)",
        base: 8_000,
        layout: Layout::OneLine,
        bytes: |n| after_url(")", n),
        link_bytes: no_link,
    },
    Shape {
        name: "a URL's own characters (N characters)",
        base: 16_000,
        layout: Layout::OneLine,
        bytes: |n| after_url("path/to?q=1&", n),
        link_bytes: no_link,
    },
    Shape {
        name: "mixed brackets after a URL (N brackets)",
        base: 8_000,
        layout: Layout::OneLine,
        bytes: |n| after_url("([{<)]}>))]]}}>>", n),
        link_bytes: no_link,
    },
    Shape {
        name: "spaces (N spaces)",
        base: 16_000,
        layout: Layout::OneLine,
        bytes: |n| " ".repeat(n).into_bytes(),
        link_bytes: no_link,
    },
    Shape {
        name: "a style change on every cell (N cells)",
        base: 16_000,
        layout: Layout::OneLine,
        bytes: |n| styled(n).into_bytes(),
        link_bytes: no_link,
    },
    Shape {
        name: "styled cells under a longer link (N link bytes, 16000 cells)",
        base: MAX_URL_BYTES / 4,
        layout: Layout::OneLine,
        bytes: |n| linked(n, LINKED_CELLS),
        link_bytes: |n| n,
    },
    Shape {
        name: "styled cells under an 8192-byte link (N cells)",
        base: 16_000,
        layout: Layout::OneLine,
        bytes: |n| linked(FIXED_LINK_BYTES, n),
        link_bytes: |_| FIXED_LINK_BYTES,
    },
    Shape {
        name: "wide characters (N characters)",
        base: 8_000,
        layout: Layout::OneLine,
        bytes: |n| cycle("漢字", n).into_bytes(),
        link_bytes: no_link,
    },
    // A cell keeps at most 256 bytes, so past that the marks are dropped and
    // only the input grows. The next shape grows the stored marks.
    Shape {
        name: "one character with many combining marks (N marks)",
        base: 8_000,
        layout: Layout::OneLine,
        bytes: |n| format!("a{}", "\u{301}".repeat(n)).into_bytes(),
        link_bytes: no_link,
    },
    Shape {
        name: "cells with 16 combining marks each (N cells)",
        base: 8_000,
        layout: Layout::OneLine,
        bytes: |n| format!("a{}", "\u{301}".repeat(16)).repeat(n).into_bytes(),
        link_bytes: no_link,
    },
    Shape {
        name: "one long word (N characters)",
        base: 16_000,
        layout: Layout::OneLine,
        bytes: |n| cycle("foo_bar-baz.", n).into_bytes(),
        link_bytes: no_link,
    },
    Shape {
        name: "many URLs in one wrapped line (N URLs)",
        base: 1_000,
        layout: Layout::OneLine,
        bytes: |n| "http://a.b ".repeat(n).into_bytes(),
        link_bytes: no_link,
    },
    Shape {
        name: "many short lines (N lines)",
        base: 4_000,
        layout: Layout::ManyLines,
        bytes: |n| "ls -l\r\n".repeat(n).into_bytes(),
        link_bytes: no_link,
    },
    Shape {
        name: "OSC 133 command blocks (N blocks)",
        base: 4_000,
        layout: Layout::ManyLines,
        bytes: command_blocks,
        link_bytes: no_link,
    },
    // What the hint detectors look for. The sizes keep a line under the limit on
    // its bytes and the targets of a screen under theirs at `4N`, so that
    // neither hides growth.
    Shape {
        name: "digits in one wrapped line (N digits)",
        base: 16_000,
        layout: Layout::OneLine,
        bytes: |n| cycle("0123456789", n).into_bytes(),
        link_bytes: no_link,
    },
    Shape {
        name: "dots in one wrapped line (N dots)",
        base: 16_000,
        layout: Layout::OneLine,
        bytes: |n| ".".repeat(n).into_bytes(),
        link_bytes: no_link,
    },
    Shape {
        name: "colons in one wrapped line (N colons)",
        base: 16_000,
        layout: Layout::OneLine,
        bytes: |n| ":".repeat(n).into_bytes(),
        link_bytes: no_link,
    },
    Shape {
        name: "hexadecimal letters in one wrapped line (N letters)",
        base: 16_000,
        layout: Layout::OneLine,
        bytes: |n| cycle("abcdef", n).into_bytes(),
        link_bytes: no_link,
    },
    // The blanks at the ends of a link are no part of its target, which is
    // found by walking them.
    Shape {
        name: "one link over blanks and then text (N blanks)",
        base: 16_000,
        layout: Layout::OneLine,
        bytes: |n| one_link(&format!("{}x", " ".repeat(n))),
        link_bytes: no_link,
    },
    Shape {
        name: "one link over text and then blanks (N blanks)",
        base: 16_000,
        layout: Layout::OneLine,
        bytes: |n| one_link(&format!("x{}", " ".repeat(n))),
        link_bytes: no_link,
    },
    Shape {
        name: "short targets in one wrapped line (N targets)",
        base: 1_000,
        layout: Layout::OneLine,
        bytes: |n| "1234 ".repeat(n).into_bytes(),
        link_bytes: no_link,
    },
    Shape {
        name: "short lines with a target each (N lines)",
        base: 1_000,
        layout: Layout::ManyLines,
        bytes: |n| "1234\r\n".repeat(n).into_bytes(),
        link_bytes: no_link,
    },
    Shape {
        name: "every kind of target in one wrapped line (N of each)",
        base: 200,
        layout: Layout::OneLine,
        bytes: |n| {
            "10.0.0.1 fe80::1 abc1234 1234 http://a.b/x "
                .repeat(n)
                .into_bytes()
        },
        link_bytes: no_link,
    },
];
