//! The things that read terminal state, each run once over a fresh terminal
//! holding one shape, with only the run itself counted.

use std::hint::black_box;

use freminal_buffer::buffer::Buffer;
use freminal_buffer::row::Row;
use freminal_common::buffer_states::row_number::RowNumber;
use freminal_fuzz::hint_targets::limits::Call;
use freminal_fuzz::hint_targets::oracles::presence_items;
use freminal_fuzz::hint_targets::screen::Screen;
use freminal_fuzz::work::WorkCounter;
use freminal_terminal_emulator::hints::{find_hints, presences};
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::io::SelectionShape;

use crate::limits::{Limit, Sample};
use crate::shapes::{COLUMNS, Layout, ROWS, Shape};

/// Scrollback that holds every shape whole, so that nothing is evicted.
const SCROLLBACK: usize = 100_000;

/// The width a resize goes to.
const RESIZED_COLUMNS: usize = 120;

/// The bound the `hint_targets` fuzz target holds `call` to, so that the two
/// cannot drift apart.
const fn hint_limit(call: Call) -> Limit {
    let bound = call.limit();
    limit(bound.fixed, bound.per_item)
}

/// Cursor home, then one character: a chunk that lands where the top screen row
/// may continue the last scrollback row.
const WRITE_AT_TOP: &[u8] = b"\x1b[HA";

/// A program's column switches, on the primary screen and around a visit to the
/// alternate one, so that the primary screen returns wider and narrower. A line
/// longer than 80 columns is on that screen each time it returns narrower, so
/// that the return wraps it and renumbers rows.
const COLUMN_SWITCHES: &[u8] = b"\x1b[?3h\x1b[?3l\x1b[?3h\
pppppppppppppppppppppppppppppppppppppppppppppppppppppppppppp\
pppppppppppppppppppppppppppppppppppppppppppppppppppppppppppp\
\x1b[?1049h\x1b[?3l\x1b[?1049l\x1b[?1049h\x1b[?3h\x1b[?1049l\x1b[?1049h\x1b[?3l\x1b[?1049l";

/// How many times [`Operation::SwitchColumns`] sends [`COLUMN_SWITCHES`],
/// whatever is held.
const COLUMN_SWITCH_ROUNDS: usize = 16;

/// A visit to the alternate screen that writes a shell-integration mark there,
/// which leaving it drops again.
const ALTERNATE_MARK_VISIT: &[u8] = b"\x1b[?1049h\x1b]133;A\x07\x1b[?1049l";

/// How many times [`Operation::MarkAlternate`] makes [`ALTERNATE_MARK_VISIT`],
/// whatever is held.
const ALTERNATE_MARK_VISITS: usize = 64;

/// A command whose rows are the whole screen and blank: its marks at the top
/// and the bottom, with nothing between them.
const BLANK_COMMAND: &[u8] =
    b"\x1b[H\x1b]133;A\x07\x1b]133;B\x07\x1b[23B\x1b]133;C\x07\x1b]133;D;0\x07";

/// What follows each of [`COLUMN_SWITCH_ROUNDS`] column switches each way.
#[derive(Clone, Copy, Debug)]
pub enum Then {
    /// Bytes the program sends.
    Send(&'static [u8]),
    Snapshot,
    Search,
    Copy,
}

impl Then {
    fn run(self, emulator: &mut TerminalEmulator) {
        match self {
            Self::Send(bytes) => emulator.handle_incoming_data(bytes),
            Self::Snapshot => {
                black_box(emulator.build_snapshot());
            }
            Self::Search => {
                black_box(emulator.internal.handler.buffer().search_text_corpus());
            }
            Self::Copy => {
                let rows = emulator.internal.handler.buffer().rows().len();
                black_box(emulator.extract_selection_text(
                    row_number(0),
                    0,
                    row_number(rows.saturating_sub(1)),
                    COLUMNS - 1,
                    SelectionShape::Linear,
                ));
            }
        }
    }
}

/// The `N` there is one write for.
const SIZE_PER_WRITE: usize = 8;

/// Which state a consumer reads, and so what its work is measured against.
#[derive(Clone, Copy, Debug)]
pub enum Reads {
    /// The bytes it is given.
    Input,
    /// The bytes [`Operation::WriteAtTop`] sends, whatever is held.
    Writes,
    /// The bytes of the commands [`Operation::CommandTexts`] reads, whatever is
    /// held.
    Commands,
    /// The bytes [`Operation::SwitchColumns`] sends, whatever is held.
    Switches,
    /// The bytes [`Operation::MarkAlternate`] sends, whatever is held.
    Visits,
    /// Everything held.
    All,
    /// The window's rows, and nothing of a line that runs past them.
    Window,
    /// What is shown or clicked, with the whole logical line it is part of.
    Line,
}

/// How the terminal is prepared before the counted part.
#[derive(Clone, Copy, Debug)]
pub enum Prepared {
    /// Nothing has been sent.
    Empty,
    /// The shape has been sent.
    Fed,
    /// Sent, then scrollback compacted and compressed as the idle tick does.
    Packed,
    /// Sent and drawn once, then one more character written.
    Redrawn,
    /// Sent to a window tall enough to show every row at once.
    OnScreen,
    /// [`Self::OnScreen`], drawn once, then one more character written.
    OnScreenRedrawn,
}

/// The counted operation.
#[derive(Clone, Copy, Debug)]
pub enum Operation {
    Parse,
    /// Writes to the first column of the screen, one for every
    /// [`SIZE_PER_WRITE`] of `N`, each a chunk of its own.
    WriteAtTop,
    /// A fixed number of column switches.
    SwitchColumns,
    /// A fixed number of visits to the alternate screen, each writing a mark.
    MarkAlternate,
    /// A fixed number of column switches, each followed by something.
    SwitchThen(Then),
    /// The wrap of a history a column switch left at another width.
    WrapHistory,
    /// [`Self::WrapHistory`] of a primary screen behind the alternate one.
    WrapParkedHistory,
    Snapshot,
    SnapshotAtTop,
    Extract(SelectionShape, Extent),
    Word,
    Line,
    Search,
    /// The texts of one batch of [`BLANK_COMMAND`]s, one for every
    /// [`SIZE_PER_WRITE`] of `N`.
    CommandTexts,
    Compact,
    Compress,
    Resize,
    /// `find_hints` on a new snapshot.
    FindHints,
    /// `presences` of what `find_hints` found, on the same snapshot. Its items
    /// are what it reads for those targets, whatever [`Consumer::reads`] says.
    Presences,
}

/// The rows a selection covers.
#[derive(Clone, Copy, Debug)]
pub enum Extent {
    /// The rows on screen.
    Window,
    /// Every row, scrollback included.
    Everything,
}

pub struct Consumer {
    pub name: &'static str,
    pub prepared: Prepared,
    pub operation: Operation,
    pub reads: Reads,
    pub limit: Limit,
}

impl Consumer {
    /// The three sizes this consumer runs `shape` at.
    ///
    /// A search or a copy after a column switch works through the history and
    /// not the screen's rows. Of one long line at the shape's own sizes the
    /// screen holds so much that the work of the smallest grows more than
    /// twice to the next, so these start at twice the size.
    pub fn sizes(&self, shape: &Shape) -> [usize; 3] {
        let from = match (self.operation, shape.layout) {
            (Operation::SwitchThen(Then::Search | Then::Copy), Layout::OneLine) => 2,
            _ => 1,
        };
        [1, 2, 4].map(|times| shape.base * from * times)
    }

    /// Why this consumer is not run over `shape`, if it is not.
    pub fn skips(&self, shape: &Shape) -> Option<&'static str> {
        (matches!(
            self.prepared,
            Prepared::OnScreen | Prepared::OnScreenRedrawn
        ) && shape.layout == Layout::ManyLines)
            .then_some("no window is as tall as thousands of lines, and no line there grows")
    }
}

const fn limit(fixed: u64, per_item: u64) -> Limit {
    Limit { fixed, per_item }
}

/// Every consumer and what it may cost.
///
/// Each limit is about twice to three times the most that the consumer was
/// measured to run over every shape: `fixed` covers what it does however little
/// it reads, and `per_item` what it does for one item. So these catch work
/// repeated for each item, not a consumer that merely became somewhat slower.
///
/// Reading or resizing packed scrollback is decoding the rows and then the work
/// of the unpacked consumer, so those two are held to what packing the same rows
/// costs, not to what they were measured to run.
pub const CONSUMERS: &[Consumer] = &[
    // Commands that yield no text still have their rows read, up to a limit.
    Consumer {
        name: "command texts of blank rows",
        prepared: Prepared::Fed,
        operation: Operation::CommandTexts,
        reads: Reads::Commands,
        limit: limit(400_000, 10),
    },
    Consumer {
        name: "parse and handle",
        prepared: Prepared::Empty,
        operation: Operation::Parse,
        reads: Reads::Input,
        limit: limit(200_000, 150),
    },
    // A lookup for every printed chunk must not unpack a block each time.
    Consumer {
        name: "writes where packed scrollback wraps onto the screen",
        prepared: Prepared::Packed,
        operation: Operation::WriteAtTop,
        reads: Reads::Writes,
        limit: limit(1_000_000, 400),
    },
    // A column switch costs what the screen costs, not what the history does.
    Consumer {
        name: "column switches over scrollback",
        prepared: Prepared::Fed,
        operation: Operation::SwitchColumns,
        reads: Reads::Switches,
        limit: limit(2_000_000, 1_000),
    },
    Consumer {
        name: "column switches over packed scrollback",
        prepared: Prepared::Packed,
        operation: Operation::SwitchColumns,
        reads: Reads::Switches,
        limit: limit(2_000_000, 1_000),
    },
    // Leaving the alternate screen drops the marks made there, and visits no
    // mark or command block made before.
    Consumer {
        name: "marks on the alternate screen",
        prepared: Prepared::Fed,
        operation: Operation::MarkAlternate,
        reads: Reads::Visits,
        limit: limit(1_000_000, 1_000),
    },
    Consumer {
        name: "column switches with unscrolling",
        prepared: Prepared::Packed,
        operation: Operation::SwitchThen(Then::Send(b"\x1b[+T")),
        reads: Reads::Switches,
        limit: limit(4_000_000, 2_000),
    },
    Consumer {
        name: "column switches with printing at the top",
        prepared: Prepared::Packed,
        operation: Operation::SwitchThen(Then::Send(b"\x1b[Hz")),
        reads: Reads::Switches,
        limit: limit(2_000_000, 1_000),
    },
    Consumer {
        name: "column switches with XTSAVE and XTRESTORE",
        prepared: Prepared::Packed,
        operation: Operation::SwitchThen(Then::Send(b"\x1b[?3s\x1b[?3l\x1b[?3r")),
        reads: Reads::Switches,
        limit: limit(3_000_000, 1_500),
    },
    Consumer {
        name: "column switches with snapshots",
        prepared: Prepared::Packed,
        operation: Operation::SwitchThen(Then::Snapshot),
        reads: Reads::Switches,
        limit: limit(8_000_000, 4_000),
    },
    Consumer {
        name: "column switches with searches",
        prepared: Prepared::Packed,
        operation: Operation::SwitchThen(Then::Search),
        reads: Reads::All,
        limit: limit(2_000_000, 4_000),
    },
    Consumer {
        name: "column switches with copies",
        prepared: Prepared::Packed,
        operation: Operation::SwitchThen(Then::Copy),
        reads: Reads::All,
        limit: limit(2_000_000, 4_000),
    },
    Consumer {
        name: "the wrap after a column switch",
        prepared: Prepared::Fed,
        operation: Operation::WrapHistory,
        reads: Reads::All,
        limit: limit(100_000, 60),
    },
    Consumer {
        name: "the wrap of packed scrollback",
        prepared: Prepared::Packed,
        operation: Operation::WrapHistory,
        reads: Reads::All,
        limit: limit(500_000, 200),
    },
    Consumer {
        name: "the wrap of a parked primary screen",
        prepared: Prepared::Fed,
        operation: Operation::WrapParkedHistory,
        reads: Reads::All,
        limit: limit(100_000, 60),
    },
    Consumer {
        name: "build_snapshot",
        prepared: Prepared::Fed,
        operation: Operation::Snapshot,
        reads: Reads::Line,
        limit: limit(200_000, 40),
    },
    Consumer {
        name: "build_snapshot after one more character",
        prepared: Prepared::Redrawn,
        operation: Operation::Snapshot,
        reads: Reads::Line,
        limit: limit(150_000, 18),
    },
    // A window searches only the rows it shows, so a wrapped line is read whole
    // only when all of it is on screen.
    Consumer {
        name: "build_snapshot of a window holding the line",
        prepared: Prepared::OnScreen,
        operation: Operation::Snapshot,
        reads: Reads::All,
        limit: limit(500_000, 300),
    },
    Consumer {
        name: "build_snapshot of that window after one more character",
        prepared: Prepared::OnScreenRedrawn,
        operation: Operation::Snapshot,
        reads: Reads::All,
        limit: limit(300_000, 150),
    },
    Consumer {
        name: "build_snapshot of packed scrollback",
        prepared: Prepared::Packed,
        operation: Operation::SnapshotAtTop,
        reads: Reads::Line,
        limit: limit(500_000, 100),
    },
    Consumer {
        name: "linear selection text on screen",
        prepared: Prepared::Fed,
        operation: Operation::Extract(SelectionShape::Linear, Extent::Window),
        reads: Reads::Window,
        limit: limit(20_000, 10),
    },
    Consumer {
        name: "block selection text on screen",
        prepared: Prepared::Fed,
        operation: Operation::Extract(SelectionShape::Block, Extent::Window),
        reads: Reads::Window,
        limit: limit(20_000, 10),
    },
    Consumer {
        name: "linear selection text of everything",
        prepared: Prepared::Fed,
        operation: Operation::Extract(SelectionShape::Linear, Extent::Everything),
        reads: Reads::All,
        limit: limit(100_000, 30),
    },
    Consumer {
        name: "block selection text of everything",
        prepared: Prepared::Fed,
        operation: Operation::Extract(SelectionShape::Block, Extent::Everything),
        reads: Reads::All,
        limit: limit(100_000, 30),
    },
    Consumer {
        name: "selection text of packed scrollback",
        prepared: Prepared::Packed,
        operation: Operation::Extract(SelectionShape::Linear, Extent::Everything),
        reads: Reads::All,
        limit: limit(500_000, 200),
    },
    Consumer {
        name: "resolve_word_around",
        prepared: Prepared::Fed,
        operation: Operation::Word,
        reads: Reads::Line,
        limit: limit(100_000, 40),
    },
    Consumer {
        name: "resolve_line_around",
        prepared: Prepared::Fed,
        operation: Operation::Line,
        reads: Reads::Line,
        limit: limit(100_000, 30),
    },
    Consumer {
        name: "search_text_corpus",
        prepared: Prepared::Fed,
        operation: Operation::Search,
        reads: Reads::All,
        limit: limit(100_000, 30),
    },
    Consumer {
        name: "idle compaction",
        prepared: Prepared::Fed,
        operation: Operation::Compact,
        reads: Reads::All,
        limit: limit(100_000, 35),
    },
    Consumer {
        name: "compaction and compression",
        prepared: Prepared::Fed,
        operation: Operation::Compress,
        reads: Reads::All,
        limit: limit(200_000, 160),
    },
    Consumer {
        name: "resize to another width",
        prepared: Prepared::Fed,
        operation: Operation::Resize,
        reads: Reads::All,
        limit: limit(100_000, 60),
    },
    Consumer {
        name: "find_hints",
        prepared: Prepared::Fed,
        operation: Operation::FindHints,
        reads: Reads::Window,
        limit: hint_limit(Call::Find),
    },
    Consumer {
        name: "find_hints of a window holding the line",
        prepared: Prepared::OnScreen,
        operation: Operation::FindHints,
        reads: Reads::All,
        limit: hint_limit(Call::Find),
    },
    Consumer {
        name: "presences of every target of that window",
        prepared: Prepared::OnScreen,
        operation: Operation::Presences,
        reads: Reads::All,
        limit: hint_limit(Call::Presences),
    },
    Consumer {
        name: "resize of packed scrollback",
        prepared: Prepared::Packed,
        operation: Operation::Resize,
        reads: Reads::All,
        limit: limit(500_000, 200),
    },
];

/// The items each kind of reading covers, taken from a freshly fed terminal.
#[derive(Clone, Copy, Debug)]
struct Held {
    input: usize,
    writes: usize,
    commands: usize,
    switches: usize,
    visits: usize,
    all: usize,
    window: usize,
}

/// A cell counts once, and once more for each byte past its first.
fn content(buffer: &Buffer, skip: usize) -> usize {
    let clusters = buffer.clusters();
    buffer
        .rows()
        .iter()
        .skip(skip)
        .flat_map(Row::cells)
        .map(|cell| cell.tchar().as_bytes_with(clusters).len().max(1))
        .sum()
}

fn held(shape: &Shape, size: usize, input: usize, buffer: &Buffer) -> Held {
    let rows = buffer.rows().len();
    let extra = rows + (shape.link_bytes)(size);
    Held {
        input,
        writes: (size / SIZE_PER_WRITE) * WRITE_AT_TOP.len(),
        commands: (size / SIZE_PER_WRITE) * BLANK_COMMAND.len(),
        switches: COLUMN_SWITCH_ROUNDS * COLUMN_SWITCHES.len(),
        visits: ALTERNATE_MARK_VISITS * ALTERNATE_MARK_VISIT.len(),
        all: content(buffer, 0) + extra,
        window: content(buffer, rows.saturating_sub(ROWS)) + extra,
    }
}

impl Held {
    const fn read_by(self, reads: Reads, layout: Layout) -> usize {
        match (reads, layout) {
            (Reads::Input, _) => self.input,
            (Reads::Writes, _) => self.writes,
            (Reads::Commands, _) => self.commands,
            (Reads::Switches, _) => self.switches,
            (Reads::Visits, _) => self.visits,
            (Reads::All, _) | (Reads::Line, Layout::OneLine) => self.all,
            (Reads::Window, _) | (Reads::Line, Layout::ManyLines) => self.window,
        }
    }
}

fn row_number(index: usize) -> RowNumber {
    let Ok(raw) = u64::try_from(index) else {
        panic!("row {index} does not fit a row number");
    };
    RowNumber::new(raw)
}

fn new_terminal(height: usize) -> TerminalEmulator {
    let (mut emulator, replies) = TerminalEmulator::new_headless(Some(SCROLLBACK));
    // Replies are not read; dropping the receiver only makes sends fail.
    drop(replies);
    if emulator.set_win_size(COLUMNS, height, 8, 16).is_err() {
        // Only the notice to the closed channel fails; the size is set.
        assert_eq!(
            emulator.win_size(),
            (COLUMNS, height),
            "the size was not set"
        );
    }
    emulator
}

fn pack(emulator: &mut TerminalEmulator) {
    let buffer = emulator.internal.handler.buffer_mut();
    black_box(buffer.compact_idle_scrollback(usize::MAX));
    black_box(buffer.compress_idle_scrollback(usize::MAX));
}

fn draw_then_write(emulator: &mut TerminalEmulator) {
    black_box(emulator.build_snapshot());
    emulator.handle_incoming_data(b"z");
}

/// Count `presences` of the targets of a new snapshot on it: the work, and what
/// it reads for them.
fn count_presences(counter: &mut WorkCounter, emulator: &mut TerminalEmulator) -> (u64, u64) {
    let snapshot = emulator.build_snapshot();
    let found = find_hints(&snapshot);
    let items = presence_items(&Screen::read(&snapshot), &found.targets);
    match counter.measure(|| {
        black_box(presences(&found.targets, &snapshot));
    }) {
        Ok(((), work)) => (work, items),
        Err(error) => panic!("{error}"),
    }
}

/// Run the operation once; only it is inside the counter.
fn count(
    counter: &mut WorkCounter,
    operation: Operation,
    size: usize,
    input: &[u8],
    emulator: &mut TerminalEmulator,
) -> u64 {
    let rows = emulator.internal.handler.buffer().rows().len();
    let last = row_number(rows.saturating_sub(1));
    let middle = row_number(rows / 2);
    let measured = match operation {
        Operation::Parse => counter.measure(|| emulator.handle_incoming_data(input)),
        Operation::WriteAtTop => {
            let writes = WRITE_AT_TOP.repeat(size / SIZE_PER_WRITE);
            counter.measure(|| emulator.handle_incoming_data(&writes))
        }
        Operation::SwitchColumns => {
            emulator.handle_incoming_data(b"\x1b[?40h");
            let switches = COLUMN_SWITCHES.repeat(COLUMN_SWITCH_ROUNDS);
            counter.measure(|| emulator.handle_incoming_data(&switches))
        }
        Operation::MarkAlternate => {
            let visits = ALTERNATE_MARK_VISIT.repeat(ALTERNATE_MARK_VISITS);
            counter.measure(|| emulator.handle_incoming_data(&visits))
        }
        Operation::WrapHistory => {
            emulator.handle_incoming_data(b"\x1b[?40h\x1b[?3h");
            counter.measure(|| {
                black_box(emulator.wrap_pending_history());
            })
        }
        Operation::WrapParkedHistory => {
            emulator.handle_incoming_data(b"\x1b[?40h\x1b[?1049h\x1b[?3h");
            counter.measure(|| {
                black_box(emulator.wrap_pending_history());
            })
        }
        Operation::SwitchThen(then) => {
            emulator.handle_incoming_data(b"\x1b[?40h");
            counter.measure(|| {
                for _ in 0..COLUMN_SWITCH_ROUNDS {
                    for switch in [b"\x1b[?3h", b"\x1b[?3l"] {
                        emulator.handle_incoming_data(switch);
                        then.run(emulator);
                    }
                }
            })
        }
        Operation::Snapshot => counter.measure(|| {
            black_box(emulator.build_snapshot());
        }),
        Operation::SnapshotAtTop => {
            emulator.set_requested_scroll_offset(usize::MAX);
            counter.measure(|| {
                black_box(emulator.build_snapshot());
            })
        }
        Operation::Extract(shape, extent) => {
            let first = row_number(match extent {
                Extent::Window => rows.saturating_sub(ROWS),
                Extent::Everything => 0,
            });
            counter.measure(|| {
                black_box(emulator.extract_selection_text(first, 0, last, COLUMNS - 1, shape));
            })
        }
        Operation::Word => counter.measure(|| {
            let buffer = emulator.internal.handler.buffer();
            black_box(buffer.resolve_word_around(middle, COLUMNS / 2));
        }),
        Operation::Line => counter.measure(|| {
            let buffer = emulator.internal.handler.buffer();
            black_box(buffer.resolve_line_around(middle));
        }),
        Operation::Search => counter.measure(|| {
            black_box(emulator.internal.handler.buffer().search_text_corpus());
        }),
        Operation::CommandTexts => {
            emulator.handle_incoming_data(b"\x1b[2J");
            black_box(emulator.internal.handler.drain_command_events());
            emulator.handle_incoming_data(&BLANK_COMMAND.repeat(size / SIZE_PER_WRITE));
            let blocks = emulator.internal.handler.drain_command_events();
            assert_eq!(blocks.len(), size / SIZE_PER_WRITE, "setup");
            counter.measure(|| {
                black_box(emulator.command_texts(&blocks, usize::MAX, usize::MAX));
            })
        }
        Operation::Compact => counter.measure(|| {
            let buffer = emulator.internal.handler.buffer_mut();
            black_box(buffer.compact_idle_scrollback(usize::MAX));
        }),
        Operation::Compress => counter.measure(|| pack(emulator)),
        Operation::Resize => {
            counter.measure(|| emulator.handle_resize_event(RESIZED_COLUMNS, ROWS, 8, 16))
        }
        Operation::FindHints => {
            let snapshot = emulator.build_snapshot();
            counter.measure(|| {
                black_box(find_hints(&snapshot));
            })
        }
        Operation::Presences => unreachable!("counted with its own items"),
    };
    match measured {
        Ok(((), work)) => work,
        Err(error) => panic!("{error}"),
    }
}

/// Build a terminal for `shape` at `size`, and count `consumer` on it.
pub fn sample(
    counter: &mut WorkCounter,
    consumer: &Consumer,
    shape: &Shape,
    size: usize,
) -> Sample {
    let input = (shape.bytes)(size);
    let mut emulator = new_terminal(ROWS);
    emulator.handle_incoming_data(&input);
    let held = held(shape, size, input.len(), emulator.internal.handler.buffer());
    match consumer.prepared {
        Prepared::Empty => emulator = new_terminal(ROWS),
        Prepared::Fed => {}
        Prepared::Packed => pack(&mut emulator),
        Prepared::Redrawn => draw_then_write(&mut emulator),
        Prepared::OnScreen | Prepared::OnScreenRedrawn => {
            let rows = emulator.internal.handler.buffer().rows().len();
            emulator = new_terminal(rows.max(ROWS));
            emulator.handle_incoming_data(&input);
            if matches!(consumer.prepared, Prepared::OnScreenRedrawn) {
                draw_then_write(&mut emulator);
            }
        }
    }
    if matches!(consumer.operation, Operation::Presences) {
        let (work, items) = count_presences(counter, &mut emulator);
        return Sample { size, work, items };
    }
    let work = count(counter, consumer.operation, size, &input, &mut emulator);
    let Ok(items) = u64::try_from(held.read_by(consumer.reads, shape.layout)) else {
        panic!("the items held do not fit a count");
    };
    Sample { size, work, items }
}
