//! Decoding a `consumer_work` input into the bytes and actions of its steps.
//!
//! An input is a header of three bytes (columns, rows, mix) and then three-byte
//! operations `(token, count, arg)`; trailing bytes are ignored. A token is
//! `token % TOKENS`, so every byte decodes. The count is a power of two,
//! `2^(count % 13)`, so that one mutation doubles a size. What `arg` means
//! depends on the token.
//!
//! Most tokens add bytes for the terminal. Four end a step: the bytes collected
//! so far are fed, the action is done, and the target's oracles run. The bytes
//! after the last such token make a final step. An input never has more than
//! [`MAX_STEPS`] steps and never more than [`EXPANDED_CAP`] expanded bytes, so
//! that an execution stays fast. Expanded bytes are the bytes sent, plus what a
//! repeat or a scroll makes out of a few of them.

use freminal_buffer::url_detect::AUTO_DETECT_SCHEMES;
use freminal_common::buffer_states::url::MAX_URL_BYTES;

/// Bytes of the header.
pub const HEADER_BYTES: usize = 3;

/// Bytes of one operation.
pub const OPERATION_BYTES: usize = 3;

/// Most expanded bytes one input can make.
pub const EXPANDED_CAP: usize = 40_000;

/// Most steps one input has, the final one included.
pub const MAX_STEPS: usize = 4;

/// Links are `2^MIN_LINK_EXPONENT` bytes to the longest the terminal accepts.
const MIN_LINK_EXPONENT: u32 = 4;
const MAX_LINK_EXPONENT: u32 = MAX_URL_BYTES.ilog2();

/// Counts are `2^0` to `2^(COUNT_EXPONENTS - 1)`.
const COUNT_EXPONENTS: u8 = 13;

/// The printable ASCII characters, one token each.
const PRINTABLE: u8 = 95;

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
    Scheme,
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
    Draw,
    Scroll,
    Resize,
    Idle,
    Margins,
);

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
}

/// How many token values there are.
#[must_use]
pub fn token_count() -> u8 {
    PRINTABLE.saturating_add(u8::try_from(NAMED_TOKENS.len()).unwrap_or(0))
}

/// Grid widths an input can ask for.
pub const COLUMN_CHOICES: [usize; 6] = [80, 2, 10, 40, 100, 132];

/// Grid heights an input can ask for.
pub const ROW_CHOICES: [usize; 5] = [24, 1, 4, 12, 40];

/// The scrollback limits an input can ask for.
pub const SCROLLBACK_CHOICES: [usize; 2] = [4_000, 100];

/// The searches run on the state: plain strings, matched case-sensitively. A
/// program does not send the query, so it is not part of the input's content.
pub const QUERIES: [&str; 14] = [
    "x",
    "a",
    "aa",
    "xx",
    "xy",
    "  ",
    "p p",
    "http://",
    "http://a.b/",
    "A",
    "\u{6f22}",
    "\u{6f22}\u{5b57}",
    "e\u{301}",
    "\u{1f600}",
];

/// Whether ligatures are shaped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ligatures {
    Off,
    On,
}

/// What a step does after feeding its bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Nothing more.
    Draw,
    /// Ask for this many rows above the live bottom, from now on.
    Scroll { rows_back: usize },
    /// Resize the grid.
    Resize { columns: usize, rows: usize },
    /// Compact scrollback and compress it, as an idle terminal does.
    Idle,
}

/// One step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub bytes: Vec<u8>,
    /// Expanded bytes of this step and every one before it.
    pub expanded: usize,
    pub action: Action,
}

/// A decoded input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub columns: usize,
    pub rows: usize,
    pub scrollback: usize,
    pub ligatures: Ligatures,
    /// Where in [`QUERIES`] the first step's search is.
    pub first_query: usize,
    /// Never empty.
    pub steps: Vec<Step>,
}

impl Plan {
    /// Where in [`QUERIES`] the search of step `step` is.
    #[must_use]
    pub const fn query_index(&self, step: usize) -> usize {
        (self.first_query + step) % QUERIES.len()
    }
}

/// `choices[byte % len]`.
fn choose<T: Copy>(choices: &[T], byte: u8) -> T {
    choices[usize::from(byte) % choices.len()]
}

/// The repeat count of a count byte.
#[must_use]
pub const fn repeat_count(count: u8) -> usize {
    1 << (count % COUNT_EXPONENTS)
}

/// The text of the link `arg` names.
///
/// Its length is `2^e` bytes, `e` the low four bits of `arg` held between 4 and
/// the exponent of [`MAX_URL_BYTES`]: a longer link is refused, and the text
/// after it would carry none. The top bit picks a body that does not compress
/// over one that is a single repeated letter. `variant` changes the last byte
/// only, so two variants are nearly the same link.
#[must_use]
pub fn link_url(arg: u8, variant: u8) -> String {
    const PREFIX: &str = "http://a.b/";
    let exponent = u32::from(arg & 0x0f).clamp(MIN_LINK_EXPONENT, MAX_LINK_EXPONENT);
    let length = 1_usize << exponent;
    let body = length - PREFIX.len() - 1;
    let mut url = String::with_capacity(length);
    url.push_str(PREFIX);
    if arg & 0x80 == 0 {
        url.extend(std::iter::repeat_n('p', body));
    } else {
        let mut state = 0x2545_f491_u32;
        url.extend((0..body).map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            char::from(b'a' + u8::try_from(state >> 24).unwrap_or(0) % 26)
        }));
    }
    url.push(char::from(b'A' + variant % 26));
    url
}

fn link_open(arg: u8, variant: u8) -> Vec<u8> {
    format!("\x1b]8;;{}\x1b\\", link_url(arg, variant)).into_bytes()
}

const LINK_CLOSE: &[u8] = b"\x1b]8;;\x1b\\";

const WIDE: [&str; 4] = [
    "\u{6f22}",
    "\u{5b57}",
    "\u{1f600}",
    "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}",
];

const COMBINING: [&str; 6] = [
    "\u{301}",
    "e\u{301}",
    "\u{200d}",
    "\u{fe0f}",
    "\u{915}\u{93f}",
    "a\u{301}\u{302}\u{303}\u{304}\u{305}\u{306}\u{307}\u{308}",
];

/// SGR parameters a [`Token::Style`] sends.
const STYLES: [&str; 14] = [
    "0",
    "1",
    "2",
    "3",
    "4",
    "4:3",
    "5",
    "7",
    "8",
    "9",
    "31",
    "38;5;208",
    "48;2;1;2;3",
    "53",
];

const LINE_BREAKS: [&[u8]; 3] = [b"\r\n", b"\n", b"\r"];

const SCREENS: [&[u8]; 4] = [b"\x1b[?1049h", b"\x1b[?1049l", b"\x1b[!p", b"\x1bc"];

const LINE_SIZES: [&[u8]; 4] = [b"\x1b#5", b"\x1b#6", b"\x1b#3", b"\x1b#4"];

/// CSI finals of an edit that takes the count as its parameter and does not add
/// rows: erase in line, erase in display, insert, delete and erase characters.
const ROW_EDITS: [char; 5] = ['K', 'J', '@', 'P', 'X'];

/// CSI finals of an edit that adds or removes `count` rows: insert lines,
/// delete lines, scroll up, scroll down.
const LINE_EDITS: [char; 4] = ['L', 'M', 'S', 'T'];

/// The bytes of one operation and how much they expand to.
struct Unit {
    bytes: Vec<u8>,
    expanded: usize,
}

impl From<Vec<u8>> for Unit {
    fn from(bytes: Vec<u8>) -> Self {
        let expanded = bytes.len();
        Self { bytes, expanded }
    }
}

impl From<&[u8]> for Unit {
    fn from(bytes: &[u8]) -> Self {
        bytes.to_vec().into()
    }
}

/// What a token that repeats sends for its `index`th repetition.
fn repeated_unit(token: Token, arg: u8, index: usize) -> Option<Unit> {
    let unit: Unit = match token {
        Token::Scheme => choose(AUTO_DETECT_SCHEMES, arg).into(),
        Token::LineBreak => choose(&LINE_BREAKS, arg).into(),
        Token::Wide => choose(&WIDE, arg).as_bytes().into(),
        Token::Combining => choose(&COMBINING, arg).as_bytes().into(),
        Token::Style => format!("\x1b[{}m", choose(&STYLES, arg))
            .into_bytes()
            .into(),
        Token::StyledCells => format!("\x1b[3{}mx", 1 + index % 7).into_bytes().into(),
        Token::LinkOpen => link_open(arg, 0).into(),
        Token::LinkClose => LINK_CLOSE.into(),
        Token::LinkedCells => {
            let mut bytes = link_open(arg, 0);
            bytes.push(b'x');
            bytes.extend_from_slice(LINK_CLOSE);
            bytes.into()
        }
        Token::LinkPairCells => {
            let variant = u8::from(index % 2 == 1);
            let mut bytes = link_open(arg, variant);
            bytes.push(b'x' + variant);
            bytes.extend_from_slice(LINK_CLOSE);
            bytes.into()
        }
        Token::LineSize => choose(&LINE_SIZES, arg).into(),
        Token::Screen => choose(&SCREENS, arg).into(),
        Token::Block => format!("\x1b]66;s={};ab\x1b\\", 2 + arg % 3)
            .into_bytes()
            .into(),
        Token::Repeat
        | Token::Region
        | Token::CursorTo
        | Token::Edit
        | Token::Draw
        | Token::Scroll
        | Token::Resize
        | Token::Idle
        | Token::Margins => return None,
    };
    Some(unit)
}

/// The edit `arg` picks.
fn edit_unit(arg: u8, count: usize) -> Unit {
    let index = usize::from(arg) % (ROW_EDITS.len() + LINE_EDITS.len() + 2);
    let on_row = ROW_EDITS.get(index);
    let on_lines = index
        .checked_sub(ROW_EDITS.len())
        .and_then(|index| LINE_EDITS.get(index));
    match (on_row, on_lines) {
        // Erasing takes a selector, not a count. In the line there are three,
        // in the display a fourth that clears the history.
        (Some(&final_byte @ ('K' | 'J')), _) => {
            let selectors = if final_byte == 'K' { 3 } else { 4 };
            format!("\x1b[{}{final_byte}", usize::from(arg / 16) % selectors)
                .into_bytes()
                .into()
        }
        (Some(&final_byte), _) => format!("\x1b[{count}{final_byte}").into_bytes().into(),
        (None, Some(&final_byte)) => {
            let bytes = format!("\x1b[{count}{final_byte}").into_bytes();
            Unit {
                expanded: bytes.len() + count,
                bytes,
            }
        }
        (None, None) if index % 2 == 0 => b"\x1bD".as_slice().into(),
        (None, None) => b"\x1bM".as_slice().into(),
    }
}

/// What a token that sends one sequence, with the count as its parameter,
/// sends.
fn single_unit(token: Token, arg: u8, count: usize, columns: usize) -> Option<Unit> {
    let unit = match token {
        // Left and right margins on a grid this wide, or the mode off.
        Token::Margins if arg == 0 => b"\x1b[?69l".as_slice().into(),
        Token::Margins => {
            let (left, right) = margin_columns(arg, columns);
            format!("\x1b[?69h\x1b[{left};{right}s").into_bytes().into()
        }
        Token::Repeat => {
            let bytes = format!("\x1b[{count}b").into_bytes();
            Unit {
                expanded: bytes.len() + count,
                bytes,
            }
        }
        // A scrolling region between two rows, or none.
        Token::Region if arg == 0 => b"\x1b[r".as_slice().into(),
        Token::Region => {
            // The bottom is below the top, or the region is refused.
            let top = 1 + usize::from(arg) % 4;
            let bottom = (2 + usize::from(arg) % 23).max(top + 1);
            format!("\x1b[{top};{bottom}r").into_bytes().into()
        }
        Token::CursorTo => format!("\x1b[{};{count}H", usize::from(arg) + 1)
            .into_bytes()
            .into(),
        Token::Edit => edit_unit(arg, count),
        _ => return None,
    };
    Some(unit)
}

/// The action a token ends its step with, if it ends one.
fn action(token: Token, count: usize, arg: u8) -> Option<Action> {
    match token {
        Token::Draw => Some(Action::Draw),
        Token::Scroll => Some(Action::Scroll {
            rows_back: if arg & 1 == 0 { count } else { 0 },
        }),
        Token::Resize => Some(Action::Resize {
            columns: choose(&COLUMN_CHOICES, arg),
            rows: choose(&ROW_CHOICES, arg / 8),
        }),
        Token::Idle => Some(Action::Idle),
        _ => None,
    }
}

/// How many shapes of left and right margins an argument picks among.
const MARGIN_SHAPES: u8 = 4;

/// The left and right margin columns, 1-based, that `arg` (not 0) asks for on a
/// grid `columns` wide. They are always a pair the terminal accepts: the left
/// before the right and the right on the grid.
///
/// The low two bits less one pick the width: nearly all of the grid, half of
/// it, one column over half, or a few columns. The rest moves the margins, and
/// for the first shape narrows it by up to two columns.
#[must_use]
pub fn margin_columns(arg: u8, columns: usize) -> (usize, usize) {
    let shift = usize::from(arg / MARGIN_SHAPES);
    let width = match arg.wrapping_sub(1) % MARGIN_SHAPES {
        0 => columns.saturating_sub(shift % 3),
        1 => columns / 2,
        2 => columns / 2 + 1,
        _ => 2 + shift % 4,
    }
    .clamp(2, columns.max(2));
    let left = shift % (columns.saturating_sub(width) + 1);
    (left + 1, left + width)
}

/// Append what one operation sends to `bytes`, up to the expansion left under
/// `cap`. `columns` is the width of the grid the bytes are applied to.
pub(crate) fn expand(
    token: u8,
    count: usize,
    arg: u8,
    columns: usize,
    bytes: &mut Vec<u8>,
    expanded: &mut usize,
    cap: usize,
) {
    let mut push = |unit: Unit| {
        let total = expanded.saturating_add(unit.expanded);
        if total > cap {
            return false;
        }
        *expanded = total;
        bytes.extend_from_slice(&unit.bytes);
        true
    };
    if token < PRINTABLE {
        for _ in 0..count {
            if !push(vec![b' ' + token].into()) {
                return;
            }
        }
        return;
    }
    let Some(&named) = NAMED_TOKENS.get(usize::from(token - PRINTABLE)) else {
        return;
    };
    if let Some(unit) = single_unit(named, arg, count, columns) {
        push(unit);
        return;
    }
    for index in 0..count {
        let Some(unit) = repeated_unit(named, arg, index) else {
            return;
        };
        if !push(unit) {
            return;
        }
    }
}

/// Decode `data`, or `None` when it is shorter than a header.
#[must_use]
pub fn decode(data: &[u8]) -> Option<Plan> {
    let (&[columns, rows, mix], operations) = data.split_first_chunk::<HEADER_BYTES>()?;
    let mut steps = Vec::new();
    let mut bytes = Vec::new();
    let mut expanded = 0;
    // The width the bytes being collected are applied at.
    let mut width = choose(&COLUMN_CHOICES, columns);
    for &[token, count, arg] in operations.as_chunks::<OPERATION_BYTES>().0 {
        let token = token % token_count();
        let count = repeat_count(count);
        let named = token
            .checked_sub(PRINTABLE)
            .and_then(|index| NAMED_TOKENS.get(usize::from(index)));
        match named.and_then(|&named| action(named, count, arg)) {
            Some(action) => {
                if let Action::Resize { columns, .. } = action {
                    width = columns;
                }
                steps.push(Step {
                    bytes: std::mem::take(&mut bytes),
                    expanded,
                    action,
                });
                if steps.len() == MAX_STEPS {
                    break;
                }
            }
            None => expand(
                token,
                count,
                arg,
                width,
                &mut bytes,
                &mut expanded,
                EXPANDED_CAP,
            ),
        }
    }
    if steps.len() < MAX_STEPS && (!bytes.is_empty() || steps.is_empty()) {
        steps.push(Step {
            bytes,
            expanded,
            action: Action::Draw,
        });
    }
    Some(Plan {
        columns: choose(&COLUMN_CHOICES, columns),
        rows: choose(&ROW_CHOICES, rows),
        scrollback: SCROLLBACK_CHOICES[usize::from(mix >> 6 & 1)],
        ligatures: if mix >> 7 == 0 {
            Ligatures::Off
        } else {
            Ligatures::On
        },
        first_query: usize::from(mix & 0x3f) % QUERIES.len(),
        steps,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An input with the default header and `operations`.
    fn input(operations: &[[u8; 3]]) -> Vec<u8> {
        [0, 0, 0]
            .into_iter()
            .chain(operations.iter().flatten().copied())
            .collect()
    }

    fn only_step(operations: &[[u8; 3]]) -> Step {
        let plan = decode(&input(operations)).unwrap();
        assert_eq!(plan.steps.len(), 1, "{:?}", plan.steps);
        plan.steps.into_iter().next().unwrap()
    }

    fn sent(operations: &[[u8; 3]]) -> String {
        String::from_utf8(only_step(operations).bytes).unwrap()
    }

    #[test]
    fn a_header_alone_is_one_empty_step_and_less_is_nothing() {
        assert_eq!(decode(&[0, 0]), None);
        let plan = decode(&[0, 0, 0]).unwrap();
        assert_eq!((plan.columns, plan.rows), (80, 24));
        assert_eq!(plan.scrollback, 4_000);
        assert_eq!(plan.ligatures, Ligatures::Off);
        assert_eq!(
            plan.steps,
            [Step {
                bytes: Vec::new(),
                expanded: 0,
                action: Action::Draw
            }]
        );
    }

    #[test]
    fn the_header_picks_the_grid_the_scrollback_ligatures_and_the_query() {
        let plan = decode(&[1, 2, 0xc3]).unwrap();
        assert_eq!((plan.columns, plan.rows), (2, 4));
        assert_eq!(plan.scrollback, 100);
        assert_eq!(plan.ligatures, Ligatures::On);
        assert_eq!(plan.query_index(0), 3);
        assert_eq!(plan.query_index(1), 4);
        assert_eq!(plan.query_index(QUERIES.len()), 3);
    }

    #[test]
    fn every_printable_character_is_a_token_and_counts_double() {
        for token in 0..PRINTABLE {
            let text = sent(&[[token, 2, 0]]);
            assert_eq!(text, String::from(char::from(b' ' + token)).repeat(4));
        }
        for count in 0..COUNT_EXPONENTS {
            assert_eq!(repeat_count(count), 1 << count);
        }
        assert_eq!(repeat_count(COUNT_EXPONENTS), 1);
    }

    #[test]
    fn every_byte_is_a_token_and_every_named_token_is_reachable() {
        for byte in 0..=u8::MAX {
            assert!(decode(&input(&[[byte, 0, 0]])).is_some());
        }
        assert_eq!(usize::from(token_count()), 95 + NAMED_TOKENS.len());
        for &token in NAMED_TOKENS {
            let plan = decode(&input(&[[token.byte(), 1, 1]])).unwrap();
            let step = &plan.steps[0];
            let acts = action(token, 2, 1).is_some();
            assert!(
                acts || !step.bytes.is_empty(),
                "{token:?} does nothing: {step:?}"
            );
            // The same token one turn later.
            assert_eq!(
                decode(&input(&[[token.byte() + token_count(), 1, 1]])),
                Some(plan)
            );
        }
    }

    #[test]
    fn tokens_send_what_their_names_say() {
        assert_eq!(sent(&[[Token::Scheme.byte(), 1, 1]]), "http://http://");
        assert_eq!(sent(&[[Token::LineBreak.byte(), 1, 0]]), "\r\n\r\n");
        assert_eq!(sent(&[[Token::Wide.byte(), 1, 0]]), "\u{6f22}\u{6f22}");
        assert_eq!(sent(&[[Token::Combining.byte(), 0, 0]]), "\u{301}");
        assert_eq!(sent(&[[Token::Style.byte(), 0, 1]]), "\x1b[1m");
        assert_eq!(
            sent(&[[Token::StyledCells.byte(), 1, 0]]),
            "\x1b[31mx\x1b[32mx"
        );
        assert_eq!(sent(&[[Token::Repeat.byte(), 3, 0]]), "\x1b[8b");
        assert_eq!(sent(&[[Token::Region.byte(), 0, 0]]), "\x1b[r");
        assert_eq!(sent(&[[Token::Region.byte(), 0, 5]]), "\x1b[2;7r");
        assert_eq!(sent(&[[Token::CursorTo.byte(), 2, 4]]), "\x1b[5;4H");
        assert_eq!(sent(&[[Token::Edit.byte(), 3, 2]]), "\x1b[8@");
        assert_eq!(sent(&[[Token::Edit.byte(), 3, 7]]), "\x1b[8S");
        assert_eq!(sent(&[[Token::Edit.byte(), 3, 9]]), "\x1bM");
        assert_eq!(sent(&[[Token::Edit.byte(), 3, 10]]), "\x1bD");
        assert_eq!(sent(&[[Token::Block.byte(), 0, 0]]), "\x1b]66;s=2;ab\x1b\\");
        assert_eq!(sent(&[[Token::Screen.byte(), 0, 0]]), "\x1b[?1049h");
        assert_eq!(sent(&[[Token::LineSize.byte(), 0, 1]]), "\x1b#6");
    }

    #[test]
    fn link_text_has_the_length_asked_for_and_variants_differ_in_the_last_byte() {
        for (arg, length) in [(0, 16), (5, 32), (13, 8_192), (0x8e, 8_192)] {
            assert_eq!(link_url(arg, 0).len(), length, "{arg}");
        }
        for arg in 0..=u8::MAX {
            assert!(link_url(arg, 0).len() <= MAX_URL_BYTES, "{arg}");
        }
        let (a, b) = (link_url(10, 0), link_url(10, 1));
        assert_eq!(a[..a.len() - 1], b[..b.len() - 1]);
        assert_ne!(a, b);
        let varied = link_url(0x8a, 0);
        assert!(
            varied
                .bytes()
                .collect::<std::collections::HashSet<_>>()
                .len()
                > 20
        );
        assert_eq!(varied, link_url(0x8a, 0));
    }

    #[test]
    fn link_tokens_open_close_and_alternate() {
        let url = link_url(5, 0);
        let open = format!("\x1b]8;;{url}\x1b\\");
        let close = "\x1b]8;;\x1b\\";
        assert_eq!(sent(&[[Token::LinkOpen.byte(), 0, 5]]), open);
        assert_eq!(sent(&[[Token::LinkClose.byte(), 0, 0]]), close);
        assert_eq!(
            sent(&[[Token::LinkedCells.byte(), 1, 5]]),
            format!("{open}x{close}").repeat(2)
        );
        assert_eq!(
            sent(&[[Token::LinkPairCells.byte(), 1, 5]]),
            format!("{open}x{close}\x1b]8;;{}\x1b\\y{close}", link_url(5, 1))
        );
    }

    #[test]
    fn action_tokens_end_a_step_each_and_the_rest_is_a_last_one() {
        let plan = decode(&input(&[
            [b'a' - b' ', 0, 0],
            [Token::Scroll.byte(), 3, 0],
            [Token::Scroll.byte(), 3, 1],
            [Token::Resize.byte(), 0, 17],
            [b'b' - b' ', 0, 0],
        ]))
        .unwrap();
        let steps: Vec<(&[u8], Action)> = plan
            .steps
            .iter()
            .map(|step| (step.bytes.as_slice(), step.action))
            .collect();
        assert_eq!(
            steps,
            [
                (&b"a"[..], Action::Scroll { rows_back: 8 }),
                (&b""[..], Action::Scroll { rows_back: 0 }),
                (
                    &b""[..],
                    Action::Resize {
                        columns: 132,
                        rows: 4
                    }
                ),
                (&b"b"[..], Action::Draw),
            ]
        );
    }

    #[test]
    fn steps_are_capped() {
        let operations = [[Token::Idle.byte(), 0, 0]; MAX_STEPS + 3];
        let plan = decode(&input(&operations)).unwrap();
        assert_eq!(plan.steps.len(), MAX_STEPS);
        assert!(plan.steps.iter().all(|step| step.action == Action::Idle));
    }

    #[test]
    fn expansion_is_capped_counting_what_a_repeat_makes() {
        let letters = [[b'a' - b' ', 12, 0]; 20];
        let plan = decode(&input(&letters)).unwrap();
        assert_eq!(plan.steps[0].expanded, EXPANDED_CAP);
        assert_eq!(plan.steps[0].bytes.len(), EXPANDED_CAP);

        let repeats = [[Token::Repeat.byte(), 12, 0]; 20];
        let plan = decode(&input(&repeats)).unwrap();
        // Each is 7 bytes sent and 4,096 made.
        assert_eq!(plan.steps[0].bytes.len(), 7 * (EXPANDED_CAP / 4_103));
        assert!(plan.steps[0].expanded <= EXPANDED_CAP);

        let links = [[Token::LinkedCells.byte(), 12, 15]; 4];
        let plan = decode(&input(&links)).unwrap();
        let expanded = plan.steps[0].expanded;
        assert!(expanded <= EXPANDED_CAP);
        assert!(expanded > EXPANDED_CAP - 40_000);
        assert_eq!(expanded, plan.steps[0].bytes.len());
    }
}
