//! The packed-attribute oracle of `sgr_attributes`.
//!
//! After every SGR code, every field of the cell attribute word equals an
//! independent per-field model, and the attributes written into cells survive
//! scrollback compaction and compression unchanged.
//!
//! The input is decoded into SGR steps, one byte each. Each step goes through
//! the real handler (`TerminalHandler::handle_sgr`), and the stored format is
//! compared with the model of `freminal_terminal_emulator::test_support::
//! sgr_model` field by field (weight, blink, underline style, italic, faint,
//! strikethrough, overline, framing, the three ideogram parts, superscript,
//! subscript, reverse video, then the packed word as a whole), so a code that
//! writes into a neighbouring field, or a clear that misses its own, names the
//! field and the step. After each step one character is written on a line of
//! its own on a three-row screen, so the text scrolls into scrollback while
//! the attributes are still changing. At the end the surviving cells must hold
//! exactly the attributes the model had when each was written; an idle
//! compaction and compression pass must change none of them, and the same
//! rows must survive the scrollback byte encoding. Every few steps the handler
//! is also asked `DECRQSS m`, and replaying its answer on a second handler must
//! give the same attributes and colours.
//!
//! The model is shared with a deterministic test in the emulator crate, which
//! runs every code and every ordered pair of codes under `cargo xtask test`;
//! the fuzzer adds long, mixed histories and the scrollback paths.

use freminal_buffer::{
    buffer::Buffer,
    compact_row::{CompactRow, LinkTable},
    row::{Row, RowJoin, RowOrigin},
};
use freminal_common::buffer_states::{
    fonts::UnderlineStyle, tchar::TChar, text_attributes::TextAttributes,
};
use freminal_terminal_emulator::ansi::FreminalAnsiParser;
use freminal_terminal_emulator::terminal_handler::TerminalHandler;
use freminal_terminal_emulator::test_support::sgr_model::{
    Mismatch, Model, ReportFailure, ReportProbe, Step,
};

/// Most steps one input runs, so a long input costs a bounded time.
pub const MAX_STEPS: usize = 600;

/// Screen columns and rows of the handler: three rows, so text reaches
/// scrollback after three steps.
const COLUMNS: usize = 8;
const ROWS: usize = 3;

/// A DECRQSS round trip runs after every this-many steps (and after the last):
/// it builds a reply, parses it and replays it, which costs about as much as
/// ten plain steps.
const REPORT_EVERY: usize = 8;

/// Rows an idle compaction or compression pass may handle.
const IDLE_BUDGET: usize = 4096;

/// The numbers a step byte selects: every code with a meaning here, a code
/// beside each of them that nothing reads, and the reset.
const CODES: [usize; 52] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 21, 22, 23, 24, 25, 27, 28, 29, 31, 42, 51, 52, 53, 54, 55, 56,
    57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 72, 73, 74, 75, 76, 91, 101, 221, 222, 10, 20, 26, 30,
    39, 49, 50,
];

/// The explicit underline styles `CSI 4 : n m` selects.
const STYLES: [UnderlineStyle; 6] = [
    UnderlineStyle::None,
    UnderlineStyle::Single,
    UnderlineStyle::Double,
    UnderlineStyle::Curly,
    UnderlineStyle::Dotted,
    UnderlineStyle::Dashed,
];

/// Why a run failed.
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum Failure {
    /// The stored format differs from the model after a step.
    Model(Mismatch),
    /// A written cell holds attributes other than the model's at that step.
    WrittenCell {
        /// Position among the surviving cells, oldest first.
        index: usize,
    },
    /// The DECRQSS report did not reproduce the state it was asked about.
    Report {
        /// The step the state was reached by.
        step: Step,
        /// What went wrong.
        failure: ReportFailure,
    },
    /// Fewer written cells survive than the buffer must keep, or more.
    CellCount {
        /// Cells the model wrote.
        written: usize,
        /// Cells found.
        found: usize,
    },
    /// Idle compaction or compression changed an attribute word.
    Compaction {
        /// Position among the surviving cells, oldest first.
        index: usize,
    },
    /// The scrollback byte encoding changed an attribute word or failed to
    /// decode.
    ByteRoundTrip,
}

/// The step a byte selects.
#[must_use]
pub fn step_for(byte: u8) -> Step {
    let index = usize::from(byte) % (CODES.len() + STYLES.len());
    CODES.get(index).map_or_else(
        || {
            let style = STYLES.get(index - CODES.len()).copied().unwrap_or_default();
            Step::Underline(style)
        },
        |code| Step::Code(*code),
    )
}

/// The attribute words of the `x` cells in the buffer, oldest first.
///
/// Rows moved into a compressed block are read back first through the
/// scrollback flatten, the decompress-on-read path the GUI uses, so every
/// retained row is read and none is skipped.
fn written_attributes(buffer: &mut Buffer) -> Vec<TextAttributes> {
    if buffer.rows().iter().any(Row::is_evicted) {
        let _ = buffer.scrollback_as_tchars_and_tags(0);
    }
    buffer
        .rows()
        .iter()
        .flat_map(|row| row.cells().iter())
        .filter(|cell| *cell.tchar() == TChar::Ascii(b'x'))
        .map(|cell| cell.tag().attributes)
        .collect()
}

/// The first position where two attribute lists differ.
fn first_difference(left: &[TextAttributes], right: &[TextAttributes]) -> Option<usize> {
    left.iter()
        .zip(right)
        .position(|(a, b)| a != b)
        .or_else(|| (left.len() != right.len()).then(|| left.len().min(right.len())))
}

/// Check the surviving cells against the attributes written, newest last.
///
/// Step `k` writes its cell on the row numbered `k`, so when the buffer has
/// dropped its `dropped` oldest rows at the scrollback limit exactly the
/// cells of the first `dropped` steps are gone. Every other written cell must
/// still be there, in order, holding the attributes the model had for it.
fn check_written(
    written: &[TextAttributes],
    found: &[TextAttributes],
    dropped: usize,
) -> Result<(), Failure> {
    let start = dropped.min(written.len());
    if found.len() != written.len() - start {
        return Err(Failure::CellCount {
            written: written.len(),
            found: found.len(),
        });
    }
    let newest = written.get(start..).unwrap_or_default();
    first_difference(newest, found).map_or(Ok(()), |index| Err(Failure::WrittenCell { index }))
}

/// Decode `data` into steps, run them, and check every oracle.
///
/// # Errors
/// Returns the first oracle failure.
pub fn run(data: &[u8]) -> Result<(), Failure> {
    run_counting(data).map(|_| ())
}

/// Scrollback rows the idle pass of one run compacted and compressed.
#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
struct IdleWork {
    compacted: usize,
    compressed: usize,
}

/// [`run`], also returning the idle pass's work so tests can check that the
/// compression path is reached.
fn run_counting(data: &[u8]) -> Result<IdleWork, Failure> {
    let mut handler = TerminalHandler::new(COLUMNS, ROWS);
    let mut parser = FreminalAnsiParser::default();
    let mut model = Model::default();
    let mut written: Vec<TextAttributes> = Vec::new();
    let mut probe = ReportProbe::attach(&mut handler);
    let steps = data.len().min(MAX_STEPS);

    for (index, byte) in data.iter().take(MAX_STEPS).enumerate() {
        let step = step_for(*byte);
        handler.handle_sgr(&step.sgr());
        model.apply(step);
        model
            .check(handler.current_format(), step)
            .map_err(Failure::Model)?;

        if index % REPORT_EVERY == REPORT_EVERY - 1 || index + 1 == steps {
            probe
                .check(&mut handler)
                .map_err(|failure| Failure::Report { step, failure })?;
        }

        written.push(model.attributes());
        handler.process_outputs(&parser.push(b"x\r\n"));
    }

    let dropped = usize::try_from(handler.buffer().row_base().get()).unwrap_or(usize::MAX);
    let before = written_attributes(handler.buffer_mut());
    check_written(&written, &before, dropped)?;

    // Compact, then compress the compacted rows, as the idle tick does.
    let buffer = handler.buffer_mut();
    let work = IdleWork {
        compacted: buffer.compact_idle_scrollback(IDLE_BUDGET),
        compressed: buffer.compress_idle_scrollback(IDLE_BUDGET),
    };
    let after = written_attributes(handler.buffer_mut());
    if let Some(index) = first_difference(&before, &after) {
        return Err(Failure::Compaction { index });
    }

    check_byte_round_trip(handler.buffer())?;
    Ok(work)
}

/// Every row survives the scrollback byte encoding with its cells equal.
fn check_byte_round_trip(buffer: &Buffer) -> Result<(), Failure> {
    for row in buffer.rows().iter().filter(|row| !row.is_evicted()) {
        let rebuilt = Row::from_cells(
            row.cells().len().max(1),
            RowOrigin::HardBreak,
            RowJoin::NewLogicalLine,
            row.cells().to_vec(),
        );
        let mut links = LinkTable::default();
        let encoded = CompactRow::from_row(&rebuilt).to_bytes(&mut links);
        let Some((decoded, consumed)) = CompactRow::from_bytes(&encoded, links.links()) else {
            return Err(Failure::ByteRoundTrip);
        };
        if consumed != encoded.len() || decoded.to_row().cells() != rebuilt.cells() {
            return Err(Failure::ByteRoundTrip);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::fonts::{
        BlinkState, FontDecorationFlags, FontWeight, Framing,
    };

    fn bold() -> TextAttributes {
        TextAttributes::new(
            FontWeight::Bold,
            FontDecorationFlags::empty(),
            BlinkState::None,
        )
    }

    fn framed() -> TextAttributes {
        let mut flags = FontDecorationFlags::empty();
        flags.set_framing(Framing::Framed);
        TextAttributes::new(FontWeight::Normal, flags, BlinkState::None)
    }

    #[test]
    fn every_step_byte_selects_a_step() {
        let mut codes = std::collections::HashSet::new();
        for byte in 0..=u8::MAX {
            match step_for(byte) {
                Step::Code(code) => {
                    codes.insert(code);
                }
                Step::Underline(_) => {}
            }
        }
        for code in [51, 52, 53, 54, 55, 60, 61, 62, 63, 64, 65, 73, 74, 75] {
            assert!(codes.contains(&code), "no byte selects SGR {code}");
        }
        assert!(matches!(
            step_for(52),
            Step::Underline(UnderlineStyle::None)
        ));
    }

    #[test]
    fn a_run_over_every_byte_value_is_clean() {
        let all: Vec<u8> = (0..=u8::MAX).collect();
        assert_eq!(run(&all), Ok(()));
        let reversed: Vec<u8> = all.iter().rev().copied().collect();
        assert_eq!(run(&reversed), Ok(()));
    }

    #[test]
    fn a_long_run_keeps_the_newest_cells_after_eviction() {
        let data: Vec<u8> = (0..MAX_STEPS * 2)
            .map(|i| u8::try_from(i * 7 % 256).unwrap_or(0))
            .collect();
        assert_eq!(run(&data), Ok(()));
    }

    #[test]
    fn every_committed_seed_is_run_whole_and_clean() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds/sgr_attributes");
        let entries = crate::corpus_files::entries(&dir);
        assert!(!entries.is_empty(), "no seed in {}", dir.display());
        for entry in entries {
            let name = entry.file_name();
            let bytes = crate::corpus_files::read(&entry.path());
            assert!(
                (1..=MAX_STEPS).contains(&bytes.len()),
                "{name:?}: {} steps, of which at most {MAX_STEPS} run",
                bytes.len()
            );
            assert_eq!(run(&bytes), Ok(()), "{name:?}");
        }
    }

    #[test]
    fn an_empty_input_is_clean() {
        assert_eq!(run(&[]), Ok(()));
    }

    #[test]
    fn a_cell_with_the_wrong_attributes_is_reported_by_position() {
        let written = [bold(), framed(), bold()];
        let found = [framed(), framed()];
        assert_eq!(
            check_written(&written, &found, 1),
            Err(Failure::WrittenCell { index: 1 })
        );
    }

    #[test]
    fn more_cells_than_were_written_is_reported() {
        let written = [bold()];
        let found = [bold(), bold()];
        assert_eq!(
            check_written(&written, &found, 0),
            Err(Failure::CellCount {
                written: 1,
                found: 2
            })
        );
    }

    #[test]
    fn a_missing_cell_with_nothing_dropped_is_reported() {
        let written = [bold(), framed(), bold()];
        assert_eq!(
            check_written(&written, &[framed(), bold()], 0),
            Err(Failure::CellCount {
                written: 3,
                found: 2
            })
        );
    }

    #[test]
    fn no_cells_after_a_write_is_reported() {
        assert_eq!(
            check_written(&[bold()], &[], 0),
            Err(Failure::CellCount {
                written: 1,
                found: 0
            })
        );
    }

    #[test]
    fn fewer_cells_than_the_dropped_rows_allow_is_reported() {
        let written = [bold(), framed(), bold()];
        assert_eq!(
            check_written(&written, &[bold()], 1),
            Err(Failure::CellCount {
                written: 3,
                found: 1
            })
        );
    }

    #[test]
    fn a_long_run_compacts_and_compresses_its_scrollback() {
        let data: Vec<u8> = (0..MAX_STEPS)
            .map(|i| u8::try_from(i * 7 % 256).unwrap_or(0))
            .collect();
        let work = run_counting(&data).expect("clean run");
        assert!(work.compacted > 0, "{work:?}");
        assert!(work.compressed > 0, "{work:?}");
    }

    #[test]
    fn the_cells_of_dropped_rows_are_excused() {
        let written = [bold(), framed(), bold()];
        assert_eq!(check_written(&written, &[framed(), bold()], 1), Ok(()));
        assert_eq!(check_written(&written, &written, 0), Ok(()));
        assert_eq!(check_written(&written, &[], 5), Ok(()));
    }

    #[test]
    fn first_difference_names_a_length_mismatch() {
        assert_eq!(first_difference(&[bold()], &[bold(), bold()]), Some(1));
        assert_eq!(first_difference(&[bold()], &[framed()]), Some(0));
        assert_eq!(first_difference(&[bold()], &[bold()]), None);
    }
}
