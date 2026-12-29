// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Operations: what the fuzzer chooses, and the decoder from bytes to them.
//!
//! An input is a four byte header (grid size, scrollback depth, how often the
//! snapshot oracles run) followed by operations. An operation is one tag byte,
//! reduced modulo the number of operations, and then its operands, each one
//! byte (a text is a count and then one byte per fragment). A byte that is
//! missing reads as zero, so every byte string decodes to something.

use freminal_buffer::row::LineWidth;
use freminal_common::buffer_states::{
    attribute_change_extent::AttributeChangeExtent,
    modes::{
        decawm::Decawm, declrmm::Declrmm, decom::Decom, irm::Irm,
        reverse_wrap_around::ReverseWrapAround, xt_rev_wrap2::XtRevWrap2,
    },
    terminal_output::RectangleParams,
    text_sizing::{
        ExplicitWidth, FractionalScale, HorizontalAlign, TextScale, TextSizing, VerticalAlign,
    },
};
use freminal_common::colors::TerminalColor;

use crate::grid_size;

/// Most operations one input decodes to.
pub const MAX_OPS: usize = 256;

/// The scrollback depths, in rows, a header byte selects. Small, so eviction
/// happens within a few operations.
pub const SCROLLBACK_LIMITS: [usize; 7] = [1, 2, 3, 4, 6, 10, 24];

/// How many operations pass between runs of the snapshot oracles, selected by
/// a header byte.
///
/// 1 is the most common: the oracles then see the effect of every single
/// operation, while the larger spacings let the incremental flatten carry
/// several operations' changes at once.
pub const SNAPSHOT_SPACINGS: [usize; 6] = [1, 1, 1, 2, 3, 7];

/// Counts a count operand selects: mostly small, sometimes past any screen.
const COUNTS: [usize; 12] = [1, 1, 1, 2, 2, 3, 4, 5, 8, 13, 40, 300];

/// The explicit widths a byte selects (`0` is the natural width).
const WIDTHS: [u32; 10] = [0, 0, 0, 1, 1, 2, 2, 3, 4, 7];

/// Most text fragments one text carries.
const MAX_FRAGMENTS: usize = 4;

/// The pieces of text an operand byte selects. Each is one grapheme or a
/// piece of one, so a few of them together make wide characters, combining
/// marks, selectors and joined sequences in every order.
const FRAGMENTS: [&str; 24] = [
    "a",
    "Z",
    " ",
    "~",
    "\u{4e2d}",
    "\u{6587}",
    "\u{1f600}",
    "\u{1f44d}",
    "e",
    "\u{301}",
    "\u{fe0e}",
    "\u{fe0f}",
    "\u{200d}",
    "\u{2764}",
    "\u{e33}",
    "\u{1f468}",
    "\u{1f469}",
    "\u{e9}",
    "\u{ff71}",
    "x",
    "mmmmmmmmmmmmmmmmmmmmmmmmmmmmmm",
    "\u{1f1fa}",
    "\u{1f1f8}",
    "\u{20}\u{20}",
];

/// The base letters a long cluster starts with.
const CLUSTER_BASES: [char; 8] = ['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h'];

/// The combining marks a long cluster is made of, each two bytes in UTF-8.
const CLUSTER_MARKS: [char; 16] = [
    '\u{300}', '\u{301}', '\u{302}', '\u{303}', '\u{304}', '\u{305}', '\u{306}', '\u{307}',
    '\u{308}', '\u{309}', '\u{30a}', '\u{30b}', '\u{30c}', '\u{30d}', '\u{30e}', '\u{30f}',
];

/// Most long clusters one [`Op::LongClusters`] carries.
const MAX_LONG_CLUSTERS: usize = 4;

/// The fewest marks a long cluster carries: a base letter and seven two-byte
/// marks are 15 bytes, one past what a cell holds inline.
const MIN_CLUSTER_MARKS: usize = 7;

/// The grid and the pacing an input asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// Terminal width in columns.
    pub columns: usize,
    /// Terminal height in rows.
    pub rows: usize,
    /// How many rows of scrollback the buffer keeps.
    pub scrollback_limit: usize,
    /// How many operations pass between runs of the snapshot oracles.
    pub snapshot_spacing: usize,
}

/// Which part of the line EL erases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EraseLine {
    /// EL 0: from the cursor to the end of the line.
    ToEnd,
    /// EL 1: from the start of the line to the cursor.
    ToStart,
    /// EL 2: the whole line.
    All,
}

/// Which part of the screen ED erases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EraseDisplay {
    /// ED 0: from the cursor to the end of the screen.
    ToEnd,
    /// ED 1: from the start of the screen to the cursor.
    ToStart,
    /// ED 2: the whole screen.
    All,
    /// ED 3: the scrollback.
    Scrollback,
    /// ED 22: the screen moves into the scrollback.
    ScreenToScrollback,
}

/// How the alternate screen is entered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlternateEntry {
    /// `?47` and `?1047`: switch, leaving the screen as it is.
    Plain,
    /// `?1049`: save the cursor, switch, and clear the screen.
    SavingAndCleared,
}

/// The attribute change a DECCARA carries: a few SGR effects that differ in
/// what they touch (a colour, the weight, everything).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttributeChoice {
    /// SGR 0: every field back to its default, the hyperlink kept.
    Reset,
    /// SGR 1.
    Bold,
    /// SGR 41 to 44: a background colour.
    Background(TerminalColor),
}

/// The background colours a byte selects.
const BACKGROUNDS: [TerminalColor; 4] = [
    TerminalColor::Red,
    TerminalColor::Green,
    TerminalColor::Yellow,
    TerminalColor::Blue,
];

/// Which marker of a command block an [`Op::CommandBlock`] sends.
///
/// Every block uses one identifier, so a step reaches the innermost open
/// block and a close ends the innermost open one, as the shell integration's
/// own markers do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockStep {
    /// OSC 133 `A`: a block opens at the cursor's row.
    Open,
    /// OSC 133 `B`: the command starts at the cursor's row.
    CommandStart,
    /// OSC 133 `C`: the output starts at the cursor's row.
    OutputStart,
    /// OSC 133 `D`: the block ends at the cursor's row.
    Close,
}

/// Which row of a wrapped pair an [`Op::EraseWrappedLine`] goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WrapSide {
    /// The row that wrapped.
    Wrapped,
    /// The row that continues it.
    Continuation,
}

/// The column of that row an [`Op::EraseWrappedLine`] erases from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WrapColumn {
    /// Column 0.
    First,
    /// Column 1.
    Second,
    /// The last column the row stores a cell in.
    LastWritten,
    /// The column before that one.
    BeforeLastWritten,
    /// The column after it.
    PastLastWritten,
    /// The last column of the screen.
    RowEnd,
}

/// What an [`Op::EraseWrappedLine`] writes when it has to make a wrap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WrapText {
    /// Narrow letters.
    Narrow,
    /// Narrow letters with a wide character where the line wraps, so the last
    /// column of the row is left unused.
    Wide,
}

/// The columns a byte selects.
const WRAP_COLUMNS: [WrapColumn; 6] = [
    WrapColumn::First,
    WrapColumn::Second,
    WrapColumn::LastWritten,
    WrapColumn::BeforeLastWritten,
    WrapColumn::PastLastWritten,
    WrapColumn::RowEnd,
];

/// One thing the fuzzer asks of the buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// An OSC 66 sequence: the sizing and the text.
    Block { sizing: TextSizing, text: String },
    /// Ordinary text, with marks and selectors joining the cell before the
    /// cursor.
    Text(String),
    /// ICH.
    InsertChars(usize),
    /// DCH.
    DeleteChars(usize),
    /// ECH.
    EraseChars(usize),
    /// EL.
    EraseLine(EraseLine),
    /// ED.
    EraseDisplay(EraseDisplay),
    /// IL.
    InsertLines(usize),
    /// DL.
    DeleteLines(usize),
    /// SU.
    ScrollUp(usize),
    /// SD.
    ScrollDown(usize),
    /// LF.
    LineFeed,
    /// RI.
    ReverseIndex,
    /// CR.
    CarriageReturn,
    /// CUP, zero-based and clamped by the buffer.
    CursorPosition { x: usize, y: usize },
    /// CUU, CUD, CUF and CUB as one signed move.
    CursorMove { dx: i32, dy: i32 },
    /// DECSC.
    SaveCursor,
    /// DECRC.
    RestoreCursor,
    /// DECSTBM, one-based as on the wire; an invalid pair resets the region.
    ScrollRegion { top: usize, bottom: usize },
    /// DECSLRM, one-based as on the wire; an invalid pair resets the margins.
    LeftRightMargins { left: usize, right: usize },
    /// DECLRMM.
    LeftRightMarginMode(Declrmm),
    /// DECAWM.
    Autowrap(Decawm),
    /// IRM.
    InsertMode(Irm),
    /// DECDWL, DECDHL and DECSWL for the cursor's row.
    LineWidth(LineWidth),
    /// A resize, which reflows when the width changes.
    Resize { columns: usize, rows: usize },
    /// `?47`, `?1047` or `?1049` set.
    EnterAlternate(AlternateEntry),
    /// The matching reset.
    LeaveAlternate,
    /// The idle compaction tick, for at most this many rows.
    CompactIdle(usize),
    /// The idle compression tick, for at most this many rows: compact
    /// scrollback is packed into compressed blocks.
    CompressIdle(usize),
    /// A sweep of the cluster table: every entry no row or compressed block
    /// holds is freed.
    ReclaimClusters,
    /// Ordinary text made of long grapheme clusters, each too long to be
    /// stored inline in a cell and so held in the cluster table.
    LongClusters(String),
    /// RIS.
    FullReset,
    /// HT.
    TabForwardOne,
    /// CHT, with a count.
    TabForward(usize),
    /// CBT, with a count.
    TabBackward(usize),
    /// HTS: a tab stop at the cursor column.
    TabSet,
    /// TBC 0: clear the tab stop at the cursor column.
    TabClear,
    /// TBC 3: clear every tab stop.
    TabClearAll,
    /// CUB, and BS as a count of one, under the reverse-wrap modes set so far.
    CursorBack(usize),
    /// `?45`.
    ReverseWrap(ReverseWrapAround),
    /// `?1045`.
    ExtendedReverseWrap(XtRevWrap2),
    /// DECOM.
    OriginMode(Decom),
    /// Unscroll (`CSI Ps + T`): SD that fills the new top lines from the
    /// scrollback when the region adjoins it.
    Unscroll(usize),
    /// A prompt mark on the cursor's row (OSC 133 `A`).
    PromptMark,
    /// One step of a command block at the cursor (OSC 133 `A`, `B`, `C`
    /// and `D` with the same identifier).
    CommandBlock(BlockStep),
    /// A small image placed with its top-left cell at the cursor, which
    /// neither moves the cursor nor stamps cells.
    PlaceImage {
        /// Width in cells, one or two.
        columns: usize,
        /// Height in cells, one to three.
        rows: usize,
    },
    /// DECCARA over the extent DECSACE selects. The corners are the raw
    /// 1-based parameters: absent, 0, inside the screen and past it.
    ChangeAttributes {
        area: RectangleParams,
        extent: AttributeChangeExtent,
        change: AttributeChoice,
    },
    /// XTSAVE of the screen's rows `first..=last` (zero-based, inside the
    /// screen), kept for the next [`Op::RestoreScreenRows`]. A range the
    /// buffer cannot copy (`first` past `last`) clears what was kept.
    SaveScreenRows {
        /// The first screen row copied.
        first: usize,
        /// The last screen row copied.
        last: usize,
    },
    /// XTRESTORE: the rows last kept by [`Op::SaveScreenRows`] are written
    /// back at the top of the screen. Nothing happens when none are kept or
    /// the width changed since.
    RestoreScreenRows,
    /// The text scrollback search reads, cut in place from the screen showing
    /// (and its scrollback) and held to the full flatten. It changes nothing.
    SearchCorpus,
    /// EL 0 on a soft-wrapped line on the screen: a CUP onto one of its rows
    /// and then the erase. With no line wrapping on the screen, one is written
    /// first, as ordinary text; if that wraps nothing either (autowrap off,
    /// one column or one row) it is an EL 0 where the cursor then is.
    EraseWrappedLine {
        /// Which wrap on the screen, counting from the top and wrapping past
        /// the last.
        pair: usize,
        /// The row that wrapped, or its continuation.
        side: WrapSide,
        /// The column erased from.
        column: WrapColumn,
        /// The screen row a wrap is made from, wrapping past the last.
        start_row: usize,
        /// What a wrap is made of.
        text: WrapText,
    },
}

/// A decoded input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    /// The grid and the pacing.
    pub header: Header,
    /// The operations, at most [`MAX_OPS`].
    pub ops: Vec<Op>,
}

/// The number of operation tags.
const OP_FAMILIES: u8 = 41;

/// The tags the first generation of operations has. A tag byte below
/// [`NEW_OPS_START`] is reduced modulo this, as it always was.
const FIRST_OP_FAMILIES: u8 = 31;

/// The first tag byte that selects one of the operations added after the
/// first [`FIRST_OP_FAMILIES`]: the last `OP_FAMILIES - FIRST_OP_FAMILIES`
/// byte values, one each, in tag order.
///
/// Growing the modulus would change what every tag byte at or above the old
/// count decodes to, and with it the meaning of every saved input. A reserved
/// block at the top of the byte range leaves every other byte alone. A later
/// generation of operations takes the block below this one and moves nothing
/// that is already there; `decoded_corpus.golden` pins what the committed
/// inputs decode to.
const NEW_OPS_START: u8 = u8::MAX - (OP_FAMILIES - FIRST_OP_FAMILIES) + 1;

/// The number of extended operations: `Unscroll` (selector 0), `PromptMark`
/// (selector 1), `ChangeAttributes` (selector 2), `CompressIdle` (selector 3),
/// `ReclaimClusters` (selector 4), `LongClusters` (selector 5),
/// `CommandBlock` (selector 6), `PlaceImage` (selector 7), `SaveScreenRows`
/// (selector 8), `RestoreScreenRows` (selector 9), `SearchCorpus`
/// (selector 10) and `EraseWrappedLine` (selector 11).
const EXTENDED_FAMILIES: u8 = 12;

/// The tag byte that introduces an extended operation: the byte after it
/// selects the operation.
///
/// Every byte of the main tag space is taken, so operations added after it
/// went full live behind this prefix. Bytes below it still decode as they
/// always did. The extended space is open-ended: operations are appended and
/// never renumbered, which keeps the meaning of every saved input. An
/// extended byte past the last operation wraps modulo the number of extended
/// operations, so every byte decodes. A prefix that ends the input is followed
/// by a missing byte, which reads as zero like any other missing operand, so
/// it decodes to extended operation 0.
///
/// A committed seed or regression must use an in-range selector: an
/// out-of-range one decodes to whichever operation the wrap lands on today and
/// to another once an operation is appended. A test fails for any committed
/// input that breaks this.
const EXTENDED_PREFIX: u8 = NEW_OPS_START - 1;

/// The operation tag a tag byte selects.
const fn tag_of(byte: u8) -> u8 {
    if byte >= NEW_OPS_START {
        FIRST_OP_FAMILIES + (byte - NEW_OPS_START)
    } else {
        byte % FIRST_OP_FAMILIES
    }
}

struct Reader<'a> {
    rest: &'a [u8],
}

impl Reader<'_> {
    const fn byte(&mut self) -> u8 {
        match self.rest.split_first() {
            Some((first, rest)) => {
                self.rest = rest;
                *first
            }
            None => 0,
        }
    }

    const fn is_empty(&self) -> bool {
        self.rest.is_empty()
    }

    fn count(&mut self) -> usize {
        pick(&COUNTS, self.byte())
    }

    fn text(&mut self) -> String {
        let fragments = 1 + usize::from(self.byte()) % MAX_FRAGMENTS;
        (0..fragments)
            .map(|_| pick(&FRAGMENTS, self.byte()))
            .collect()
    }

    /// A run of long grapheme clusters. Each takes three bytes: the base
    /// letter, the first mark and how many marks follow (seven to nine). The
    /// three together make 384 distinct clusters, so a run mostly makes new
    /// ones and sometimes repeats one.
    fn long_clusters(&mut self) -> String {
        let clusters = 1 + usize::from(self.byte()) % MAX_LONG_CLUSTERS;
        let mut text = String::new();
        for _ in 0..clusters {
            text.push(pick(&CLUSTER_BASES, self.byte()));
            let first = usize::from(self.byte());
            let marks = MIN_CLUSTER_MARKS + usize::from(self.byte()) % 3;
            for step in 0..marks {
                text.push(CLUSTER_MARKS[(first + step) % CLUSTER_MARKS.len()]);
            }
        }
        text
    }

    fn sizing(&mut self) -> TextSizing {
        let scale = self.byte();
        let width = self.byte();
        let numerator = self.byte();
        let denominator = self.byte();
        let align = self.byte();
        // Half the sizings carry no fraction, so the fraction-free shapes stay
        // common.
        let fractional = if numerator & 0x80 == 0 {
            None
        } else {
            FractionalScale::from_clamped(
                u32::from(numerator & 0x0f),
                u32::from(denominator & 0x0f),
            )
        };
        TextSizing {
            scale: TextScale::clamped(u32::from(scale % 8)),
            width: ExplicitWidth::clamped(pick(&WIDTHS, width)),
            fractional,
            vertical: VerticalAlign::from_clamped(u32::from(align & 3)),
            horizontal: HorizontalAlign::from_clamped(u32::from((align >> 2) & 3)),
        }
    }

    /// One corner parameter: absent, 0, or a value from 1 to 29 (past most
    /// screens' edges, so clamping is reached).
    fn corner(&mut self) -> Option<usize> {
        match self.byte() % 32 {
            30 | 31 => None,
            value => Some(usize::from(value)),
        }
    }

    fn rectangle(&mut self) -> RectangleParams {
        RectangleParams {
            top: self.corner(),
            left: self.corner(),
            bottom: self.corner(),
            right: self.corner(),
        }
    }

    fn signed(&mut self) -> i32 {
        i32::from(i8::from_ne_bytes([self.byte()]) % 13)
    }
}

/// The entry of `table` a byte selects, wrapping.
fn pick<T: Copy, const N: usize>(table: &[T; N], byte: u8) -> T {
    const { assert!(N > 0) };
    table[usize::from(byte) % N]
}

/// The extended operation the byte after [`EXTENDED_PREFIX`] selects.
fn decode_extended_op(reader: &mut Reader<'_>, rows: usize) -> Op {
    match reader.byte() % EXTENDED_FAMILIES {
        0 => Op::Unscroll(reader.count()),
        1 => Op::PromptMark,
        2 => decode_change_attributes(reader),
        3 => Op::CompressIdle(reader.count()),
        4 => Op::ReclaimClusters,
        5 => Op::LongClusters(reader.long_clusters()),
        6 => Op::CommandBlock(match reader.byte() % 4 {
            0 => BlockStep::Open,
            1 => BlockStep::CommandStart,
            2 => BlockStep::OutputStart,
            _ => BlockStep::Close,
        }),
        7 => {
            let size = reader.byte();
            Op::PlaceImage {
                columns: 1 + usize::from(size & 1),
                rows: 1 + usize::from(size >> 1) % 3,
            }
        }
        8 => Op::SaveScreenRows {
            first: usize::from(reader.byte()) % rows,
            last: usize::from(reader.byte()) % rows,
        },
        9 => Op::RestoreScreenRows,
        10 => Op::SearchCorpus,
        _ => Op::EraseWrappedLine {
            pair: usize::from(reader.byte()),
            side: if reader.byte() & 1 == 1 {
                WrapSide::Continuation
            } else {
                WrapSide::Wrapped
            },
            column: pick(&WRAP_COLUMNS, reader.byte()),
            start_row: usize::from(reader.byte()) % rows,
            text: if reader.byte() & 1 == 1 {
                WrapText::Wide
            } else {
                WrapText::Narrow
            },
        },
    }
}

fn decode_change_attributes(reader: &mut Reader<'_>) -> Op {
    let area = reader.rectangle();
    let extent = if reader.byte() & 1 == 1 {
        AttributeChangeExtent::Rectangle
    } else {
        AttributeChangeExtent::Stream
    };
    let change = match reader.byte() % 6 {
        0 => AttributeChoice::Reset,
        1 => AttributeChoice::Bold,
        value => AttributeChoice::Background(pick(&BACKGROUNDS, value)),
    };
    Op::ChangeAttributes {
        area,
        extent,
        change,
    }
}

/// The next operation: an extended one behind its prefix, or one of the main
/// tag space.
fn decode_next(reader: &mut Reader<'_>, rows: usize) -> Op {
    let first = reader.byte();
    if first == EXTENDED_PREFIX {
        decode_extended_op(reader, rows)
    } else {
        decode_op(first, reader, rows)
    }
}

fn decode_op(first: u8, reader: &mut Reader<'_>, rows: usize) -> Op {
    let tag = tag_of(first);
    match tag {
        0 => {
            let sizing = reader.sizing();
            Op::Block {
                sizing,
                text: reader.text(),
            }
        }
        1 => Op::Text(reader.text()),
        2 => Op::InsertChars(reader.count()),
        3 => Op::DeleteChars(reader.count()),
        4 => Op::EraseChars(reader.count()),
        5 => Op::EraseLine(match reader.byte() % 3 {
            0 => EraseLine::ToEnd,
            1 => EraseLine::ToStart,
            _ => EraseLine::All,
        }),
        6 => Op::EraseDisplay(match reader.byte() % 5 {
            0 => EraseDisplay::ToEnd,
            1 => EraseDisplay::ToStart,
            2 => EraseDisplay::All,
            3 => EraseDisplay::Scrollback,
            _ => EraseDisplay::ScreenToScrollback,
        }),
        7 => Op::InsertLines(reader.count()),
        8 => Op::DeleteLines(reader.count()),
        9 => Op::ScrollUp(reader.count()),
        10 => Op::ScrollDown(reader.count()),
        11 => Op::LineFeed,
        12 => Op::ReverseIndex,
        13 => Op::CarriageReturn,
        14 => Op::CursorPosition {
            x: usize::from(reader.byte()) % 64,
            y: usize::from(reader.byte()) % (rows + 1),
        },
        15 => Op::CursorMove {
            dx: reader.signed(),
            dy: reader.signed(),
        },
        16 => Op::SaveCursor,
        17 => Op::RestoreCursor,
        18 => Op::ScrollRegion {
            top: usize::from(reader.byte()) % (rows + 2),
            bottom: usize::from(reader.byte()) % (rows + 2),
        },
        19 => Op::LeftRightMargins {
            left: usize::from(reader.byte()) % 24,
            right: usize::from(reader.byte()) % 24,
        },
        20 => Op::LeftRightMarginMode(if reader.byte() & 1 == 1 {
            Declrmm::Enabled
        } else {
            Declrmm::Disabled
        }),
        21 => Op::Autowrap(if reader.byte() & 1 == 1 {
            Decawm::AutoWrap
        } else {
            Decawm::NoAutoWrap
        }),
        22 => Op::InsertMode(if reader.byte() & 1 == 1 {
            Irm::Insert
        } else {
            Irm::Replace
        }),
        23 => Op::LineWidth(match reader.byte() % 4 {
            0 => LineWidth::Normal,
            1 => LineWidth::DoubleWidth,
            2 => LineWidth::DoubleHeightTop,
            _ => LineWidth::DoubleHeightBottom,
        }),
        24 => {
            let (columns, rows) = grid_size(reader.byte(), reader.byte());
            Op::Resize { columns, rows }
        }
        25 => Op::EnterAlternate(if reader.byte() & 1 == 1 {
            AlternateEntry::SavingAndCleared
        } else {
            AlternateEntry::Plain
        }),
        26 => Op::LeaveAlternate,
        27 => Op::CompactIdle(reader.count()),
        28 => Op::FullReset,
        29 => Op::Block {
            // A tall block without a fraction: the shape most rules are about.
            sizing: TextSizing {
                scale: TextScale::clamped(u32::from(reader.byte() % 6) + 2),
                ..TextSizing::default()
            },
            text: reader.text(),
        },
        30 => Op::Block {
            // An explicit width, one row tall.
            sizing: TextSizing {
                width: ExplicitWidth::clamped(u32::from(reader.byte() % 7) + 1),
                ..TextSizing::default()
            },
            text: reader.text(),
        },
        _ => decode_cursor_mode_op(tag, reader),
    }
}

/// Tags 31 and up: tabs and tab stops, cursor back, and the modes that steer
/// them. Split from [`decode_op`] only to keep each function short.
fn decode_cursor_mode_op(tag: u8, reader: &mut Reader<'_>) -> Op {
    match tag {
        31 => Op::TabForwardOne,
        32 => Op::TabForward(reader.count()),
        33 => Op::TabBackward(reader.count()),
        34 => Op::TabSet,
        35 => Op::TabClear,
        36 => Op::TabClearAll,
        37 => Op::CursorBack(reader.count()),
        38 => Op::ReverseWrap(if reader.byte() & 1 == 1 {
            ReverseWrapAround::WrapAround
        } else {
            ReverseWrapAround::DontWrap
        }),
        39 => Op::ExtendedReverseWrap(if reader.byte() & 1 == 1 {
            XtRevWrap2::Enabled
        } else {
            XtRevWrap2::Disabled
        }),
        _ => Op::OriginMode(if reader.byte() & 1 == 1 {
            Decom::OriginMode
        } else {
            Decom::NormalCursor
        }),
    }
}

/// Decode `data` into a header and at most [`MAX_OPS`] operations.
#[must_use]
pub fn decode_input(data: &[u8]) -> Input {
    let mut reader = Reader { rest: data };
    let (columns, rows) = grid_size(reader.byte(), reader.byte());
    let header = Header {
        columns,
        rows,
        scrollback_limit: pick(&SCROLLBACK_LIMITS, reader.byte()),
        snapshot_spacing: pick(&SNAPSHOT_SPACINGS, reader.byte()),
    };
    let mut ops = Vec::new();
    while !reader.is_empty() && ops.len() < MAX_OPS {
        ops.push(decode_next(&mut reader, header.rows));
    }
    Input { header, ops }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::noise;
    use super::*;

    #[test]
    fn every_byte_string_decodes_and_the_operation_count_is_capped() {
        assert_eq!(decode_input(&[]).ops, Vec::new());
        for seed in 0..40 {
            let input = decode_input(&noise(seed, 3000));
            assert!(input.ops.len() <= MAX_OPS);
            assert!(input.header.columns >= 1 && input.header.rows >= 1);
            assert!(input.header.snapshot_spacing >= 1);
            assert!(input.header.scrollback_limit >= 1);
        }
    }

    #[test]
    fn the_header_picks_the_grid_from_the_shared_size_tables() {
        let input = decode_input(&[10, 7, 0, 0]);
        assert_eq!((input.header.columns, input.header.rows), (80, 24));
        assert_eq!(input.header.scrollback_limit, SCROLLBACK_LIMITS[0]);
        assert_eq!(input.header.snapshot_spacing, SNAPSHOT_SPACINGS[0]);
    }

    #[test]
    fn a_block_operand_run_picks_each_sizing_field() {
        // Tag 0, scale 3, width index 5 (2), fraction on with 1/2, v=2, h=1,
        // then one fragment, the CJK character.
        let input = decode_input(&[0, 0, 0, 0, 0, 3, 5, 0x81, 2, 0b0110, 0, 4]);
        let [Op::Block { sizing, text }] = input.ops.as_slice() else {
            panic!("expected one block, got {:?}", input.ops);
        };
        assert_eq!(sizing.scale.get(), 3);
        assert_eq!(sizing.width.get(), 2);
        assert_eq!(
            sizing.fractional,
            FractionalScale::from_clamped(1, 2),
            "the fraction"
        );
        assert_eq!(sizing.vertical, VerticalAlign::from_clamped(2));
        assert_eq!(sizing.horizontal, HorizontalAlign::from_clamped(1));
        assert_eq!(text, "\u{4e2d}");
    }

    #[test]
    fn an_improper_fraction_is_no_fraction() {
        // 5/3 is not proper.
        let input = decode_input(&[0, 0, 0, 0, 0, 1, 0, 0x85, 3, 0, 0, 0]);
        let [Op::Block { sizing, .. }] = input.ops.as_slice() else {
            panic!("expected one block, got {:?}", input.ops);
        };
        assert_eq!(sizing.fractional, None);
    }

    #[test]
    fn an_extended_prefix_selects_its_operation_and_wraps_past_the_last_extended_operation() {
        // Count byte 5 is COUNTS[5] = 3.
        for selector in [0, 12, 24, 252] {
            let input = decode_input(&[0, 0, 0, 0, EXTENDED_PREFIX, selector, 5]);
            assert_eq!(input.ops, [Op::Unscroll(3)], "selector {selector}");
        }
        for selector in [1, 13, 25, 253] {
            let input = decode_input(&[0, 0, 0, 0, EXTENDED_PREFIX, selector, 5]);
            assert_eq!(
                input.ops,
                [Op::PromptMark, Op::EraseLine(EraseLine::ToEnd)],
                "selector {selector}: the byte after it is the next operation's tag"
            );
        }
        // A prefix that ends the input reads missing bytes as zero.
        assert_eq!(
            decode_input(&[0, 0, 0, 0, EXTENDED_PREFIX]).ops,
            [Op::Unscroll(1)]
        );
        // The byte below the prefix still decodes as it always did.
        assert_eq!(
            decode_input(&[0, 0, 0, 0, EXTENDED_PREFIX - 1]).ops,
            [Op::CompactIdle(1)],
            "244 % 31 is 27"
        );
        assert_eq!(
            decode_input(&[0, 0, 0, 0, NEW_OPS_START]).ops,
            [Op::TabForwardOne]
        );
    }

    #[test]
    fn extended_operation_two_decodes_the_corners_the_extent_and_the_change() {
        // Corners 1, 0, 30 (absent) and 40 (40 % 32 is 8); extent byte 1 is
        // the rectangle; change byte 2 selects `BACKGROUNDS[2 % 4]`, yellow.
        let input = decode_input(&[0, 0, 0, 0, EXTENDED_PREFIX, 2, 1, 0, 30, 40, 1, 2]);
        assert_eq!(
            input.ops,
            [Op::ChangeAttributes {
                area: RectangleParams {
                    top: Some(1),
                    left: Some(0),
                    bottom: None,
                    right: Some(8),
                },
                extent: AttributeChangeExtent::Rectangle,
                change: AttributeChoice::Background(TerminalColor::Yellow),
            }]
        );
        // Missing operands read as zero: the stream, SGR 0, corner 0.
        assert_eq!(
            decode_input(&[0, 0, 0, 0, EXTENDED_PREFIX, 2]).ops,
            [Op::ChangeAttributes {
                area: RectangleParams {
                    top: Some(0),
                    left: Some(0),
                    bottom: Some(0),
                    right: Some(0),
                },
                extent: AttributeChangeExtent::Stream,
                change: AttributeChoice::Reset,
            }]
        );
    }

    /// A committed input with an out-of-range extended selector decodes to
    /// whatever the wrap lands on, and to something else once an operation is
    /// appended, so none may use one.
    #[test]
    fn no_committed_input_uses_an_out_of_range_extended_selector() {
        for kind in ["seeds", "regressions"] {
            let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(kind)
                .join("multicell_ops");
            for entry in crate::corpus_files::entries(&dir) {
                let data = crate::corpus_files::read(&entry.path());
                let mut reader = Reader { rest: &data };
                let (_, rows) = grid_size(reader.byte(), reader.byte());
                let _ = (reader.byte(), reader.byte());
                let mut decoded = 0;
                while !reader.is_empty() && decoded < MAX_OPS {
                    if reader.rest.first() == Some(&EXTENDED_PREFIX) {
                        let selector = reader.rest.get(1).copied().unwrap_or(0);
                        assert!(
                            selector < EXTENDED_FAMILIES,
                            "{kind}/{:?} uses extended selector {selector}",
                            entry.file_name()
                        );
                    }
                    let _ = decode_next(&mut reader, rows);
                    decoded += 1;
                }
            }
        }
    }

    #[test]
    fn every_operation_tag_decodes_to_a_distinct_family() {
        let mut families = std::collections::BTreeSet::new();
        for tag in 0..OP_FAMILIES {
            let byte = if tag < FIRST_OP_FAMILIES {
                tag
            } else {
                NEW_OPS_START + (tag - FIRST_OP_FAMILIES)
            };
            let input = decode_input(&[0, 0, 0, 0, byte]);
            let [op] = input.ops.as_slice() else {
                panic!("tag {tag} gave {:?}", input.ops);
            };
            let name = format!("{op:?}");
            families.insert(name.split([' ', '(', '{']).next().unwrap_or("").to_owned());
        }
        for selector in 0..EXTENDED_FAMILIES {
            let input = decode_input(&[0, 0, 0, 0, EXTENDED_PREFIX, selector]);
            let [op] = input.ops.as_slice() else {
                panic!("extended {selector} gave {:?}", input.ops);
            };
            let name = format!("{op:?}");
            families.insert(name.split([' ', '(', '{']).next().unwrap_or("").to_owned());
        }
        // `Block` is three tags (a general sizing, a tall one and an explicit
        // width), so the 41 tags make 39 families, and each extended
        // operation adds one.
        assert_eq!(
            families.len(),
            usize::from(OP_FAMILIES) - 2 + usize::from(EXTENDED_FAMILIES)
        );
    }

    #[test]
    fn the_command_block_and_placement_operations_decode_from_their_selectors() {
        for (byte, step) in [
            (0, BlockStep::Open),
            (1, BlockStep::CommandStart),
            (2, BlockStep::OutputStart),
            (3, BlockStep::Close),
            (7, BlockStep::Close),
        ] {
            assert_eq!(
                decode_input(&[0, 0, 0, 0, EXTENDED_PREFIX, 6, byte]).ops,
                [Op::CommandBlock(step)],
                "step byte {byte}"
            );
        }
        // The low bit of the size byte adds a column; the rest selects one to
        // three rows.
        for (byte, columns, rows) in [(0, 1, 1), (5, 2, 3), (3, 2, 2), (4, 1, 3)] {
            assert_eq!(
                decode_input(&[0, 0, 0, 0, EXTENDED_PREFIX, 7, byte]).ops,
                [Op::PlaceImage { columns, rows }],
                "size byte {byte}"
            );
        }
    }

    #[test]
    fn the_screen_row_operations_decode_from_their_selectors_and_bound_their_rows() {
        // A 1-row-high header (row table index 0), so every row byte is 0.
        let header = [0, 0, 0, 0];
        let with = |tail: &[u8]| {
            let mut bytes = header.to_vec();
            bytes.extend_from_slice(tail);
            decode_input(&bytes).ops
        };
        assert_eq!(
            with(&[EXTENDED_PREFIX, 8, 200, 201]),
            [Op::SaveScreenRows { first: 0, last: 0 }]
        );
        assert_eq!(with(&[EXTENDED_PREFIX, 9]), [Op::RestoreScreenRows]);
        assert_eq!(with(&[EXTENDED_PREFIX, 21]), [Op::RestoreScreenRows]);
        // Four rows (row table index 3): the bytes wrap onto the screen.
        let four = decode_input(&[0, 3, 0, 0, EXTENDED_PREFIX, 8, 5, 3]).ops;
        assert_eq!(four, [Op::SaveScreenRows { first: 1, last: 3 }]);
    }

    #[test]
    fn extended_operation_ten_is_the_search_corpus_and_takes_no_operand() {
        assert_eq!(
            decode_input(&[0, 0, 0, 0, EXTENDED_PREFIX, 10, 11]).ops,
            [Op::SearchCorpus, Op::LineFeed]
        );
    }

    #[test]
    fn extended_operation_eleven_decodes_the_wrap_the_side_and_the_column() {
        // Four rows (row table index 3).
        let decoded = |tail: &[u8]| {
            let mut bytes = vec![0, 3, 0, 0, EXTENDED_PREFIX, 11];
            bytes.extend_from_slice(tail);
            decode_input(&bytes).ops
        };
        let op = |pair, side, column, start_row, text| Op::EraseWrappedLine {
            pair,
            side,
            column,
            start_row,
            text,
        };
        for (byte, column) in (0..).zip(WRAP_COLUMNS) {
            assert_eq!(
                decoded(&[7, 0, byte]),
                [op(7, WrapSide::Wrapped, column, 0, WrapText::Narrow)],
                "column byte {byte}"
            );
        }
        assert_eq!(
            decoded(&[255, 3, 7, 6, 3]),
            [op(
                255,
                WrapSide::Continuation,
                WrapColumn::Second,
                2,
                WrapText::Wide
            )]
        );
        // Missing operands read as zero.
        assert_eq!(
            decoded(&[]),
            [op(
                0,
                WrapSide::Wrapped,
                WrapColumn::First,
                0,
                WrapText::Narrow
            )]
        );
    }

    #[test]
    fn the_cluster_table_operations_decode_from_their_selectors() {
        // Count byte 8 is COUNTS[8] = 8.
        assert_eq!(
            decode_input(&[0, 0, 0, 0, EXTENDED_PREFIX, 3, 8]).ops,
            [Op::CompressIdle(8)]
        );
        assert_eq!(
            decode_input(&[0, 0, 0, 0, EXTENDED_PREFIX, 4]).ops,
            [Op::ReclaimClusters]
        );
    }

    #[test]
    fn a_long_cluster_run_is_whole_clusters_each_too_long_to_store_inline() {
        // Two clusters: base 'c' with 8 marks from mark 1, base 'a' with 7
        // marks from mark 15 (which wraps to mark 0 and on).
        let input = decode_input(&[0, 0, 0, 0, EXTENDED_PREFIX, 5, 1, 2, 1, 1, 0, 15, 0]);
        let [Op::LongClusters(text)] = input.ops.as_slice() else {
            panic!("expected one long-cluster run, got {:?}", input.ops);
        };
        let clusters: Vec<&str> = {
            let mut starts: Vec<usize> = text
                .char_indices()
                .filter(|(_, c)| CLUSTER_BASES.contains(c))
                .map(|(at, _)| at)
                .collect();
            starts.push(text.len());
            starts
                .windows(2)
                .map(|pair| &text[pair[0]..pair[1]])
                .collect()
        };
        assert_eq!(clusters.len(), 2, "{text:?}");
        assert!(clusters[0].starts_with('c') && clusters[1].starts_with('a'));
        assert_eq!(clusters[0].chars().count(), 1 + 8);
        assert_eq!(clusters[1].chars().count(), 1 + 7);
        for cluster in clusters {
            assert!(
                cluster.len() > freminal_common::buffer_states::tchar::TCHAR_MAX_UTF8_LEN,
                "{cluster:?} would be stored inline"
            );
        }
    }

    #[test]
    fn different_long_cluster_bytes_make_different_clusters() {
        let mut texts = std::collections::BTreeSet::new();
        for base in 0..8 {
            for first in 0..16 {
                for marks in 0..3 {
                    let input =
                        decode_input(&[0, 0, 0, 0, EXTENDED_PREFIX, 5, 0, base, first, marks]);
                    let [Op::LongClusters(text)] = input.ops.as_slice() else {
                        panic!("expected one long-cluster run, got {:?}", input.ops);
                    };
                    texts.insert(text.clone());
                }
            }
        }
        assert_eq!(
            texts.len(),
            8 * 16 * 3,
            "every combination is its own cluster"
        );
    }
}
