//! Decoding a `hint_targets` input into the bytes and actions of its steps.
//!
//! An input is a header of three bytes (columns, rows, scrollback) and then
//! three-byte operations `(token, count, arg)`; trailing bytes are ignored. A
//! token is `token % token_count()`, so every byte decodes, and the count is
//! `repeat_count(count)`, a power of two. The first 95 tokens are the printable
//! ASCII characters. The tokens shared with `consumer_work` send what they send
//! there ([`crate::consumer_work::input`]); the others send whole targets of
//! each kind, thick cells, links over their own address and links with an id.
//!
//! Three tokens end a step: draw, scroll the view and resize. The bytes after
//! the last of them make a final step. An input never has more than
//! [`MAX_STEPS`] steps nor more than [`EXPANDED_CAP`] expanded bytes.
//!
//! **Some output costs the terminal far more than its bytes**, and an input
//! made of it would take over the time a run allows one. Such output counts for
//! more of [`EXPANDED_CAP`].
//!
//! - Clearing the screen: an erase in display (`CSI 0 J`, `1 J`, `2 J`) and
//!   entering the alternate screen with `?1049h`. With a background colour set
//!   each writes every cell, a few bytes for 40,000 cells on the largest grid.
//!   Each counts one byte more for every [`CLEARED_CELLS_PER_BYTE`] cells of
//!   the grid, whatever the colour, which is not followed.
//! - Output between left and right margins. A scroll between them moves the
//!   cells of every row of the region one by one. Between margins a few columns
//!   apart, every second character or so scrolls, and each character of a text
//!   sizing block of scale `s` can take a line of its own and scroll by `s`
//!   rows. So once margins have been set, each byte counts as [`MARGIN_WEIGHT`]
//!   bytes, and each row a block can scroll as [`SCROLL_CHARGE`] more.

use crate::consumer_work::input::{self as shared, repeat_count};

/// Bytes of the header.
pub const HEADER_BYTES: usize = 3;

/// Bytes of one operation.
pub const OPERATION_BYTES: usize = 3;

/// Most expanded bytes one input can make. Enough for more targets than a
/// window is allowed, with room for the rest of an input around them.
pub const EXPANDED_CAP: usize = 64_000;

/// What each byte sent once margins have been set counts for, in expanded
/// bytes.
pub const MARGIN_WEIGHT: usize = 3;

/// What each row that a block can scroll between margins counts for, in
/// expanded bytes.
pub const SCROLL_CHARGE: usize = 10;

/// How many cells of a cleared screen count as one expanded byte.
pub const CLEARED_CELLS_PER_BYTE: usize = 100;

/// Most steps one input has, the final one included.
pub const MAX_STEPS: usize = 6;

/// The printable ASCII characters, one token each.
const PRINTABLE: u8 = 95;

/// Grid widths an input can ask for.
pub const COLUMN_CHOICES: [usize; 6] = [80, 2, 10, 40, 132, 400];

/// Grid heights an input can ask for.
pub const ROW_CHOICES: [usize; 6] = [24, 1, 4, 12, 50, 100];

/// The scrollback limits an input can ask for.
pub const SCROLLBACK_CHOICES: [usize; 2] = [4_000, 100];

/// Rows above the window that a scroll asks to have flattened as well, as the
/// GUI does for folded command blocks.
pub const EXTRA_ROW_CHOICES: [usize; 4] = [0, 3, 1, 40];

/// The targets a [`Token::Sample`] writes, at least one of each kind.
pub const SAMPLES: [&str; 12] = [
    "10.0.0.1",
    "192.168.100.200",
    "fe80::1",
    "fe80::1%eth0",
    "2001:db8::8a2e:370:7334",
    "::ffff:10.1.2.3",
    "abc1234",
    "3f786850e387550fdab836ed7e6dc881de23001b",
    "1234",
    "9876543210",
    "https://a.b/x",
    "file:///tmp/a",
];

/// The OSC 66 metadata a [`Token::Sized`] sends.
pub const SIZES: [&str; 6] = ["w=7", "s=2", "s=3", "w=2", "s=2:w=3", "w=1"];

/// The combining marks a [`Token::Thick`] cell has: cells of 255, 63, 15 and 3
/// bytes. A cell keeps at most 256.
pub const THICK_MARKS: [usize; 4] = [127, 31, 7, 1];

/// Declares the tokens after the printable characters, in token order.
macro_rules! tokens {
    ($($name:ident),+ $(,)?) => {
        /// A token that is not a printable ASCII character.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Token {
            $($name),+
        }

        /// Every [`Token`], in the order their token values have.
        pub const NAMED_TOKENS: &[Token] = &[$(Token::$name),+];
    };
}

tokens!(
    LineBreak,
    Wide,
    Combining,
    Style,
    StyledCells,
    LinkOpen,
    LinkClose,
    LinkedCells,
    LinkPairCells,
    Repeat,
    Region,
    CursorTo,
    Edit,
    LineSize,
    Screen,
    Block,
    Margins,
    Sample,
    Sized,
    Thick,
    LinkedAddress,
    Draw,
    Scroll,
    Resize,
    IdLinks,
);

/// What a [`Token`] does.
enum Effect {
    /// The same as a token of `consumer_work`.
    Shared(shared::Token),
    /// Sends one unit, the count of times.
    Units(fn(u8) -> Vec<u8>),
    /// Ends the step.
    Ends(Action),
}

impl Token {
    /// The token byte that decodes to this token.
    #[must_use]
    pub fn byte(self) -> u8 {
        let index = NAMED_TOKENS
            .iter()
            .position(|token| *token == self)
            .and_then(|index| u8::try_from(index).ok());
        PRINTABLE.saturating_add(index.unwrap_or(0))
    }

    fn effect(self, count: usize, arg: u8) -> Effect {
        match self {
            Self::LineBreak => Effect::Shared(shared::Token::LineBreak),
            Self::Wide => Effect::Shared(shared::Token::Wide),
            Self::Combining => Effect::Shared(shared::Token::Combining),
            Self::Style => Effect::Shared(shared::Token::Style),
            Self::StyledCells => Effect::Shared(shared::Token::StyledCells),
            Self::LinkOpen => Effect::Shared(shared::Token::LinkOpen),
            Self::LinkClose => Effect::Shared(shared::Token::LinkClose),
            Self::LinkedCells => Effect::Shared(shared::Token::LinkedCells),
            Self::LinkPairCells => Effect::Shared(shared::Token::LinkPairCells),
            Self::Repeat => Effect::Shared(shared::Token::Repeat),
            Self::Region => Effect::Shared(shared::Token::Region),
            Self::CursorTo => Effect::Shared(shared::Token::CursorTo),
            Self::Edit => Effect::Shared(shared::Token::Edit),
            Self::LineSize => Effect::Shared(shared::Token::LineSize),
            Self::Screen => Effect::Shared(shared::Token::Screen),
            Self::Block => Effect::Shared(shared::Token::Block),
            Self::Margins => Effect::Shared(shared::Token::Margins),
            Self::Sample => Effect::Units(sample),
            Self::Sized => Effect::Units(sized),
            Self::Thick => Effect::Units(thick),
            Self::LinkedAddress => Effect::Units(linked_address),
            Self::IdLinks => Effect::Units(id_links),
            Self::Draw => Effect::Ends(Action::Draw),
            Self::Scroll => Effect::Ends(Action::Scroll {
                rows_back: if arg & 1 == 0 { count } else { 0 },
                extra_rows: EXTRA_ROW_CHOICES[usize::from(arg >> 1) % EXTRA_ROW_CHOICES.len()],
            }),
            Self::Resize => Effect::Ends(Action::Resize {
                columns: COLUMN_CHOICES[usize::from(arg) % COLUMN_CHOICES.len()],
                rows: ROW_CHOICES[usize::from(arg / 8) % ROW_CHOICES.len()],
            }),
        }
    }
}

/// How many token values there are.
#[must_use]
pub fn token_count() -> u8 {
    PRINTABLE.saturating_add(u8::try_from(NAMED_TOKENS.len()).unwrap_or(0))
}

/// One target of [`SAMPLES`], then a blank unless the high bit of `arg` is set,
/// which runs the copies into each other.
fn sample(arg: u8) -> Vec<u8> {
    let mut bytes = SAMPLES[usize::from(arg & 0x7f) % SAMPLES.len()]
        .as_bytes()
        .to_vec();
    if arg & 0x80 == 0 {
        bytes.push(b' ');
    }
    bytes
}

/// A text sizing block holding one of [`SAMPLES`]: the low four bits of `arg`
/// pick the target, the high four the size. The choices past the last sample
/// put two targets in the one block, so that they share its cells.
fn sized(arg: u8) -> Vec<u8> {
    let (size, text) = sized_parts(arg);
    format!("\x1b]66;{size};{text}\x1b\\").into_bytes()
}

/// The metadata and text of the block `arg` asks for.
fn sized_parts(arg: u8) -> (&'static str, String) {
    let choice = usize::from(arg & 0x0f);
    let text = choice.checked_sub(SAMPLES.len()).map_or_else(
        || SAMPLES[choice].to_owned(),
        |pair| format!("{} {}", SAMPLES[pair], SAMPLES[pair + 4]),
    );
    (SIZES[usize::from(arg >> 4) % SIZES.len()], text)
}

/// The rows that one block of `token` with `arg` can scroll: its scale for each
/// character of its text. Zero for a token that sends no block.
fn scrolled_rows(token: u8, arg: u8) -> usize {
    if token == Token::Sized.byte() {
        let (size, text) = sized_parts(arg);
        let scale = match size.as_bytes() {
            [b's', b'=', scale @ b'1'..=b'7', ..] => usize::from(scale - b'0'),
            _ => 1,
        };
        scale * text.len()
    } else if token == Token::Block.byte() {
        // What `consumer_work` sends: two characters of scale 2 to 4.
        2 * (2 + usize::from(arg % 3))
    } else {
        0
    }
}

/// One cell of many bytes: a letter and combining marks.
fn thick(arg: u8) -> Vec<u8> {
    let marks = THICK_MARKS[usize::from(arg) % THICK_MARKS.len()];
    format!("a{}", "\u{301}".repeat(marks)).into_bytes()
}

/// A link whose text is its own address, then a blank.
fn linked_address(arg: u8) -> Vec<u8> {
    let url = shared::link_url(arg, 0);
    format!("\x1b]8;;{url}\x1b\\{url}\x1b]8;;\x1b\\ ").into_bytes()
}

/// Two linked cells side by side whose links differ in one thing only: the id,
/// for one address, or the address, for one id. The low bit of `arg` swaps
/// which comes first, the next one picks the thing that differs.
fn id_links(arg: u8) -> Vec<u8> {
    let mut links = if arg & 2 == 0 {
        [("a", "http://a.b/a"), ("b", "http://a.b/a")]
    } else {
        [("a", "http://a.b/a"), ("a", "http://a.b/b")]
    };
    if arg & 1 != 0 {
        links.reverse();
    }
    let [(first, one), (second, other)] = links;
    format!("\x1b]8;id={first};{one}\x1b\\x\x1b]8;id={second};{other}\x1b\\y\x1b]8;;\x1b\\")
        .into_bytes()
}

/// What a step does after feeding its bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Nothing more.
    Draw,
    /// Ask for this many rows above the live bottom, and this many more above
    /// the window.
    Scroll { rows_back: usize, extra_rows: usize },
    /// Resize the grid.
    Resize { columns: usize, rows: usize },
}

/// One step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub bytes: Vec<u8>,
    pub action: Action,
}

/// A decoded input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub columns: usize,
    pub rows: usize,
    pub scrollback: usize,
    /// Never empty.
    pub steps: Vec<Step>,
}

/// The bytes being collected for a step.
struct Pending {
    bytes: Vec<u8>,
    /// Expanded bytes of every step so far.
    expanded: usize,
    /// The width the bytes are applied at.
    width: usize,
    /// The height they are applied at.
    height: usize,
    margins: Margins,
}

/// Whether left and right margins have been asked for. Resets that clear them
/// are not followed, which only charges more.
#[derive(Clone, Copy)]
enum Margins {
    Unset,
    Set,
}

impl Pending {
    /// Append what the operation sends, or return the action it ends the step
    /// with.
    fn take(&mut self, token: u8, count: usize, arg: u8) -> Option<Action> {
        if token == Token::Margins.byte() {
            self.margins = if arg == 0 {
                Margins::Unset
            } else {
                Margins::Set
            };
        }
        let scroll = match self.margins {
            Margins::Unset => 0,
            Margins::Set => SCROLL_CHARGE * scrolled_rows(token, arg),
        };
        // The tokens that can cost more than their bytes. A block and a screen
        // switch are sent `count` times, so one at a time, each charged as it
        // is sent; an edit is one sequence with the count as its parameter.
        let (times, each) = if token == Token::Edit.byte() {
            (1, count)
        } else if token == Token::Screen.byte() || scroll > 0 {
            (count, 1)
        } else {
            return self.send(token, count, arg);
        };
        for _ in 0..times {
            let (length, expanded) = (self.bytes.len(), self.expanded);
            let action = self.send(token, each, arg);
            debug_assert!(action.is_none(), "a charged token ends no step");
            let sent = self.bytes.get(length..).unwrap_or_default();
            let charge = if clears_the_screen(sent) {
                scroll + self.width * self.height / CLEARED_CELLS_PER_BYTE
            } else {
                scroll
            };
            let total = self.expanded.saturating_add(charge);
            if sent.is_empty() || total > EXPANDED_CAP {
                self.bytes.truncate(length);
                self.expanded = expanded;
                break;
            }
            self.expanded = total;
        }
        None
    }

    /// Append what the token sends `count` times, or return the action it ends
    /// the step with.
    fn send(&mut self, token: u8, count: usize, arg: u8) -> Option<Action> {
        let weight = match self.margins {
            Margins::Unset => 1,
            Margins::Set => MARGIN_WEIGHT,
        };
        let before = self.expanded;
        // As much as fits when each byte counts `weight` times.
        let cap = before + EXPANDED_CAP.saturating_sub(before) / weight;
        let effect = token
            .checked_sub(PRINTABLE)
            .and_then(|index| NAMED_TOKENS.get(usize::from(index)))
            .map(|named| named.effect(count, arg));
        let token = match effect {
            // A printable character has the same value in both formats.
            None => token,
            Some(Effect::Shared(named)) => named.byte(),
            Some(Effect::Units(unit)) => {
                let unit = unit(arg);
                for _ in 0..count {
                    let total = self.expanded.saturating_add(unit.len());
                    if total > cap {
                        break;
                    }
                    self.expanded = total;
                    self.bytes.extend_from_slice(&unit);
                }
                self.weigh(before, weight);
                return None;
            }
            Some(Effect::Ends(action)) => return Some(action),
        };
        shared::expand(
            token,
            count,
            arg,
            self.width,
            &mut self.bytes,
            &mut self.expanded,
            cap,
        );
        self.weigh(before, weight);
        None
    }

    /// Count the bytes sent since `before` `weight` times.
    const fn weigh(&mut self, before: usize, weight: usize) {
        self.expanded = before + (self.expanded - before) * weight;
    }
}

/// Whether `sequence` erases the display or enters the alternate screen
/// cleared. Erasing only the scrollback (`CSI 3 J`) is cheap.
const fn clears_the_screen(sequence: &[u8]) -> bool {
    matches!(
        sequence,
        b"\x1b[0J" | b"\x1b[1J" | b"\x1b[2J" | b"\x1b[?1049h"
    )
}

/// Decode `data`, or `None` when it is shorter than a header.
#[must_use]
pub fn decode(data: &[u8]) -> Option<Plan> {
    let (&[columns, rows, scrollback], operations) = data.split_first_chunk::<HEADER_BYTES>()?;
    let columns = COLUMN_CHOICES[usize::from(columns) % COLUMN_CHOICES.len()];
    let rows = ROW_CHOICES[usize::from(rows) % ROW_CHOICES.len()];
    let mut steps = Vec::new();
    let mut pending = Pending {
        bytes: Vec::new(),
        expanded: 0,
        width: columns,
        height: rows,
        margins: Margins::Unset,
    };
    for &[token, count, arg] in operations.as_chunks::<OPERATION_BYTES>().0 {
        let Some(action) = pending.take(token % token_count(), repeat_count(count), arg) else {
            continue;
        };
        if let Action::Resize { columns, rows } = action {
            pending.width = columns;
            pending.height = rows;
        }
        steps.push(Step {
            bytes: std::mem::take(&mut pending.bytes),
            action,
        });
        if steps.len() == MAX_STEPS {
            break;
        }
    }
    if steps.len() < MAX_STEPS && (!pending.bytes.is_empty() || steps.is_empty()) {
        steps.push(Step {
            bytes: pending.bytes,
            action: Action::Draw,
        });
    }
    Some(Plan {
        columns,
        rows,
        scrollback: SCROLLBACK_CHOICES[usize::from(scrollback) % SCROLLBACK_CHOICES.len()],
        steps,
    })
}
