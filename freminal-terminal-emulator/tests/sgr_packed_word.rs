// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Every SGR code against an independent per-field model of the packed
//! attribute word.
//!
//! The handler keeps weight, blink and every decoration in one three-byte
//! word. After each code, every field must equal the model's, so a code that
//! writes into a neighbouring field, or a clear that misses its own, fails
//! here with the field and the step. The word must also survive the scrollback
//! row encoding.

use freminal_buffer::{
    cell::Cell,
    compact_row::{CompactRow, LinkTable},
    row::{Row, RowJoin, RowOrigin},
};
use freminal_common::buffer_states::{
    cell_width::{CellWidth, WidthSource},
    fonts::UnderlineStyle,
    tchar::TChar,
};
use freminal_terminal_emulator::ansi::FreminalAnsiParser;
use freminal_terminal_emulator::terminal_handler::TerminalHandler;
use freminal_terminal_emulator::test_support::sgr_model::{Model, ReportProbe, Step};

/// Every code `CSI <n> m` can name here: all of 0 to 110 (so every code with
/// a meaning and the gaps between them), the two private intensity codes, and
/// one number nothing reads.
fn every_step() -> Vec<Step> {
    let mut steps: Vec<Step> = (0..=110).map(Step::Code).collect();
    steps.extend([Step::Code(221), Step::Code(222), Step::Code(1000)]);
    steps.extend(
        [
            UnderlineStyle::None,
            UnderlineStyle::Single,
            UnderlineStyle::Double,
            UnderlineStyle::Curly,
            UnderlineStyle::Dotted,
            UnderlineStyle::Dashed,
        ]
        .map(Step::Underline),
    );
    steps
}

/// Codes that, together, set every field of the packed word.
const SATURATING: [usize; 15] = [1, 2, 3, 4, 6, 9, 51, 53, 60, 62, 64, 73, 74, 7, 8];

/// A handler with the report probe attached.
fn probed() -> (TerminalHandler, ReportProbe) {
    let mut handler = TerminalHandler::new(80, 24);
    let probe = ReportProbe::attach(&mut handler);
    (handler, probe)
}

fn reset(handler: &mut TerminalHandler, model: &mut Model) {
    handler.handle_sgr(&Step::Code(0).sgr());
    *model = Model::default();
}

fn run(handler: &mut TerminalHandler, model: &mut Model, step: Step) {
    handler.handle_sgr(&step.sgr());
    model.apply(step);
    assert_eq!(
        model.check(handler.current_format(), step),
        Ok(()),
        "model {model:?}, stored {:?}",
        handler.current_format().attributes
    );
}

#[test]
fn every_code_from_the_default_state_changes_only_its_own_fields() {
    let mut handler = TerminalHandler::new(80, 24);
    let mut model = Model::default();
    for step in every_step() {
        reset(&mut handler, &mut model);
        run(&mut handler, &mut model, step);
    }
}

#[test]
fn every_code_from_the_saturated_state_changes_only_its_own_fields() {
    let mut handler = TerminalHandler::new(80, 24);
    let mut model = Model::default();
    for step in every_step() {
        reset(&mut handler, &mut model);
        for code in SATURATING {
            run(&mut handler, &mut model, Step::Code(code));
        }
        run(&mut handler, &mut model, step);
    }
}

#[test]
fn every_ordered_pair_of_codes_agrees_with_the_model() {
    let steps = every_step();
    let mut handler = TerminalHandler::new(80, 24);
    let mut model = Model::default();
    for first in &steps {
        for second in &steps {
            reset(&mut handler, &mut model);
            run(&mut handler, &mut model, *first);
            run(&mut handler, &mut model, *second);
        }
    }
}

#[test]
fn codes_in_one_sequence_through_the_parser_agree_with_the_model() {
    let sequences: [&[usize]; 6] = [
        &[51, 53, 60, 73],
        &[52, 55, 61, 74, 65],
        &[1, 2, 3, 62, 63, 64, 75],
        &[51, 52, 54, 53, 55],
        &[73, 74, 75, 60, 61, 65],
        &[5, 6, 25, 21, 24, 9, 29, 22],
    ];
    for numbers in sequences {
        let text: Vec<String> = numbers.iter().map(ToString::to_string).collect();
        let bytes = format!("\x1b[{}m", text.join(";"));
        let mut handler = TerminalHandler::new(80, 24);
        let mut parser = FreminalAnsiParser::default();
        handler.process_outputs(&parser.push(bytes.as_bytes()));
        let mut model = Model::default();
        for number in numbers {
            model.apply(Step::Code(*number));
        }
        let last = Step::Code(numbers[numbers.len() - 1]);
        assert_eq!(model.check(handler.current_format(), last), Ok(()));
    }
}

#[test]
fn the_packed_word_survives_the_scrollback_row_encoding() {
    let steps = every_step();
    let mut handler = TerminalHandler::new(80, 24);
    let mut model = Model::default();
    let mut cells = Vec::new();
    for step in &steps {
        run(&mut handler, &mut model, *step);
        cells.push(Cell::new(
            TChar::Ascii(b'a'),
            handler.current_format().clone(),
            CellWidth::Single,
            WidthSource::Natural,
        ));
    }
    let row = Row::from_cells(
        cells.len(),
        RowOrigin::HardBreak,
        RowJoin::NewLogicalLine,
        cells,
    );
    let mut links = LinkTable::default();
    let encoded = CompactRow::from_row(&row).to_bytes(&mut links);
    let Some((decoded, consumed)) = CompactRow::from_bytes(&encoded, links.links()) else {
        panic!("a row written by to_bytes failed to decode");
    };
    assert_eq!(consumed, encoded.len());
    assert_eq!(decoded.to_row().cells(), row.cells());
    // The cells really did differ, or the comparison proves nothing.
    let distinct: std::collections::HashSet<_> = row
        .cells()
        .iter()
        .map(|cell| cell.tag().attributes)
        .collect();
    assert!(distinct.len() > 10, "{} distinct words", distinct.len());
}

#[test]
fn the_decrqss_report_reproduces_the_state_from_the_default_state() {
    let (mut handler, mut probe) = probed();
    let mut model = Model::default();
    for step in every_step() {
        reset(&mut handler, &mut model);
        run(&mut handler, &mut model, step);
        assert_eq!(probe.check(&mut handler), Ok(()), "after {step:?}");
    }
}

#[test]
fn the_decrqss_report_reproduces_the_state_from_the_saturated_state() {
    let (mut handler, mut probe) = probed();
    let mut model = Model::default();
    for step in every_step() {
        reset(&mut handler, &mut model);
        for code in SATURATING {
            run(&mut handler, &mut model, Step::Code(code));
        }
        run(&mut handler, &mut model, step);
        assert_eq!(probe.check(&mut handler), Ok(()), "after {step:?}");
    }
}

#[test]
fn the_decrqss_report_reproduces_the_state_after_every_ordered_pair() {
    let steps = every_step();
    let (mut handler, mut probe) = probed();
    let mut model = Model::default();
    for first in &steps {
        for second in &steps {
            reset(&mut handler, &mut model);
            run(&mut handler, &mut model, *first);
            run(&mut handler, &mut model, *second);
            assert_eq!(
                probe.check(&mut handler),
                Ok(()),
                "after {first:?}, {second:?}"
            );
        }
    }
}

/// Text written after `CSI 8 m` carries the concealed attribute into the
/// flattened window the renderer reads, `CSI 28 m` and `CSI 0 m` stop it, and
/// `CSI 7 ; 8 m` keeps both.
#[test]
fn written_cells_carry_conceal_into_the_flattened_window() {
    use freminal_common::buffer_states::{cursor::ReverseVideo, fonts::Concealment};

    let mut handler = TerminalHandler::new(20, 4);
    let mut parser = FreminalAnsiParser::default();
    let outputs = parser.push(b"a\x1b[8mb\x1b[28mc\x1b[8md\x1b[0me\x1b[7;8mf");
    handler.process_outputs(&outputs);
    let (chars, tags, _, _) = handler.buffer_mut().visible_as_tchars_and_tags(0);
    let tag_of = |index: usize| {
        tags.iter()
            .find(|tag| tag.start <= index && index < tag.end)
            .unwrap_or_else(|| panic!("no tag covers char {index}"))
    };
    assert_eq!(&chars[..6], &(*b"abcdef").map(TChar::Ascii));
    let concealment = |index: usize| tag_of(index).attributes.concealment();
    assert_eq!(concealment(0), Concealment::Visible);
    assert_eq!(concealment(1), Concealment::Concealed);
    assert_eq!(concealment(2), Concealment::Visible);
    assert_eq!(concealment(3), Concealment::Concealed);
    assert_eq!(concealment(4), Concealment::Visible);
    assert_eq!(concealment(5), Concealment::Concealed);
    assert_eq!(tag_of(5).colors.reverse_video, ReverseVideo::On);
}
