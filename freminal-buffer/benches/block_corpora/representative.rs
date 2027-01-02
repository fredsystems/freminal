// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Scrollback as a terminal really holds it: captured command output.
//!
//! The text is captured rather than generated so that nobody has to guess the
//! distribution. Line lengths, blank lines, how often the colour changes and how
//! much one line repeats the one before are what the programs printed. All of
//! them decide how large a block is and how well it compresses. The transcripts
//! are committed files, so every run and every commit measures the same bytes.
//!
//! The commands' output is captured; the prompts between them were written in, and
//! the user, host, home directory and commit author were replaced. Replace them
//! in any transcript added here too.
//!
//! Three were chosen because they differ in what fills a serialised row:
//!
//! - **Shell session**: prompts, listings, `git`, `rg`, source text, a mistyped
//!   command. Short rows, blank lines between commands, many kinds of content
//!   in one block. The usual case.
//! - **Build and test**: `cargo build`, then `cargo nextest run`. Long lines, many
//!   of which wrap, nearly the same as their neighbours and with about six runs
//!   of colour each. Logs like this fill a scrollback fastest.
//! - **Coloured diff**: `git diff` of Rust source. Text that repeats little, and
//!   whole rows in one colour.
//!
//! The rows are made by a [`Buffer`], as in production, so soft wrapping and the
//! unused end of a row are right without being modelled. In particular a row
//! stores no cells past the last one written: the blank space right of a short
//! line costs nothing in a block, so none is added here.

use freminal_buffer::buffer::Buffer;
use freminal_common::{
    buffer_states::{
        cluster_table::ClusterTable,
        fonts::{FontDecorations, FontWeight},
        format_tag::FormatTag,
        tchar::TChar,
    },
    colors::TerminalColor,
};

use super::{HEIGHT, WIDTH};

/// What encloses the parameters of an SGR sequence in the transcript files:
/// `⟦1;32⟧` is `ESC [ 1 ; 32 m`. The files stay reviewable text, and no `m` runs
/// into the word after it, which a spelling check would read as one word.
const SGR_OPEN: char = '⟦';
const SGR_CLOSE: char = '⟧';

/// The scrollback limit of a new [`Buffer`].
const DEFAULT_SCROLLBACK_ROWS: usize = 10_000;

/// A captured piece of terminal output, at least one full block long.
#[derive(Clone, Copy, Debug)]
pub enum Transcript {
    ShellSession,
    BuildAndTest,
    ColouredDiff,
}

impl Transcript {
    pub const ALL: [Self; 3] = [Self::ShellSession, Self::BuildAndTest, Self::ColouredDiff];

    /// Benchmark-id suffix.
    pub const fn label(self) -> &'static str {
        match self {
            Self::ShellSession => "shell_session",
            Self::BuildAndTest => "build_and_test",
            Self::ColouredDiff => "coloured_diff",
        }
    }

    const fn text(self) -> &'static str {
        match self {
            Self::ShellSession => include_str!("shell_session.txt"),
            Self::BuildAndTest => include_str!("build_and_test.txt"),
            Self::ColouredDiff => include_str!("coloured_diff.txt"),
        }
    }

    /// A buffer with this transcript printed into it, over and over, until it
    /// holds at least `rows` rows.
    ///
    /// # Panics
    ///
    /// If `rows` is more than a buffer keeps, which printing could never reach.
    pub fn buffer_of_rows(self, rows: usize) -> Buffer {
        assert!(
            rows <= DEFAULT_SCROLLBACK_ROWS + HEIGHT,
            "a buffer never holds {rows} rows"
        );
        let mut buf = Buffer::new(WIDTH, HEIGHT);
        for line in self.text().lines().cycle() {
            if buf.rows().len() >= rows {
                break;
            }
            print_line(&mut buf, line);
        }
        buf
    }
}

/// Print one transcript line and move to the start of the next row.
fn print_line(buf: &mut Buffer, line: &str) {
    let mut pieces = line.split(SGR_OPEN);
    print_text(buf, pieces.next().unwrap());
    for piece in pieces {
        let (params, text) = piece.split_once(SGR_CLOSE).unwrap();
        let mut tag = buf.format().clone();
        for param in params.split(';') {
            apply_sgr(&mut tag, param.parse().unwrap());
        }
        buf.set_format(tag);
        print_text(buf, text);
    }
    buf.handle_cr();
    buf.handle_lf();
}

/// Print text that holds no escape sequence. A tab moves the cursor, as it does
/// in a terminal.
fn print_text(buf: &mut Buffer, text: &str) {
    for (i, part) in text.split('\t').enumerate() {
        if i > 0 {
            buf.tab_forward(1);
        }
        buf.insert_text(&TChar::from_str_lossy(part, &mut ClusterTable::new()));
    }
}

/// Apply one SGR parameter. Only those the transcripts use are known, and any
/// other panics, so a new transcript cannot lose its formatting unnoticed.
fn apply_sgr(tag: &mut FormatTag, param: u8) {
    let color = match param {
        0 => {
            *tag = FormatTag::default();
            return;
        }
        1 => {
            tag.attributes.set_font_weight(FontWeight::Bold);
            return;
        }
        2 => {
            tag.attributes
                .modify_decorations(|d| d.insert(FontDecorations::Faint));
            return;
        }
        31 => TerminalColor::Red,
        32 => TerminalColor::Green,
        33 => TerminalColor::Yellow,
        34 => TerminalColor::Blue,
        35 => TerminalColor::Magenta,
        36 => TerminalColor::Cyan,
        92 => TerminalColor::BrightGreen,
        other => panic!("SGR {other} is not handled"),
    };
    tag.colors.set_color(color);
}
