//! Every token of the input format, and every choice within one, does in the
//! emulator what it is for. A sequence the terminal refuses would leave a token
//! that costs input and tests nothing.

use std::collections::BTreeSet;
use std::sync::Arc;

use freminal_buffer::row::LineWidth;
use freminal_buffer::url_detect::AUTO_DETECT_SCHEMES;
use freminal_common::buffer_states::buffer_type::BufferType;
use freminal_common::buffer_states::cluster_table::ClusterLookup;
use freminal_common::buffer_states::modes::declrmm::Declrmm;
use freminal_common::buffer_states::tchar::TChar;
use freminal_common::buffer_states::url::Url;
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;

use crate::consumer_work::input::{
    COLUMN_CHOICES, NAMED_TOKENS, ROW_CHOICES, Step, Token, decode, link_url, margin_columns,
};
use crate::consumer_work::session::{CELL_PX, apply};

/// One operation of an input.
type Operation = [u8; 3];

const fn text(character: u8) -> Operation {
    [character - b' ', 0, 0]
}

fn token(token: Token, count: u8, arg: u8) -> Operation {
    [token.byte(), count, arg]
}

/// The emulator after `operations` on the default grid, and its snapshot.
fn after(operations: &[Operation]) -> (TerminalEmulator, Arc<TerminalSnapshot>) {
    let data: Vec<u8> = [0, 0, 0]
        .into_iter()
        .chain(operations.iter().flatten().copied())
        .collect();
    run(&data)
}

/// The emulator after the input `data`, and its snapshot.
fn run(data: &[u8]) -> (TerminalEmulator, Arc<TerminalSnapshot>) {
    let plan = decode(data).unwrap();
    let (mut emulator, _replies) = TerminalEmulator::new_headless(Some(plan.scrollback));
    emulator.handle_resize_event(plan.columns, plan.rows, CELL_PX.0, CELL_PX.1);
    for Step { bytes, action, .. } in &plan.steps {
        emulator.handle_incoming_data(bytes);
        apply(&mut emulator, *action);
    }
    let snapshot = emulator.build_snapshot();
    (emulator, snapshot.into())
}

/// The text of the screen, one string for each row, without trailing blanks.
fn screen(snapshot: &TerminalSnapshot) -> Vec<String> {
    snapshot
        .visible_chars
        .split(|cell| matches!(cell, TChar::NewLine))
        .map(|row| {
            row.iter()
                .map(|cell| match cell {
                    TChar::Cluster(id) => snapshot.clusters.cluster_str(*id).unwrap(),
                    TChar::Space => " ",
                    TChar::Ascii(_) | TChar::Utf8(..) | TChar::NewLine => {
                        std::str::from_utf8(cell.as_bytes_with(&snapshot.clusters)).unwrap()
                    }
                })
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect()
}

/// The link of the cell at `index` of the flat screen, if it has one.
fn link_at(snapshot: &TerminalSnapshot, index: usize) -> Option<Arc<Url>> {
    snapshot
        .visible_tags
        .iter()
        .find(|tag| (tag.start..tag.end).contains(&index))
        .and_then(|tag| tag.url.clone())
}

/// The colours and attributes of the first cell, as text.
fn look(snapshot: &TerminalSnapshot) -> String {
    let tag = snapshot.visible_tags.first().unwrap();
    format!("{:?} {:?}", tag.colors, tag.attributes)
}

#[test]
fn a_printable_character_is_written() {
    let (_, snapshot) = after(&[[b'a' - b' ', 2, 0]]);
    assert_eq!(screen(&snapshot)[0], "aaaa");
}

#[test]
fn every_scheme_is_written() {
    for (arg, scheme) in (0_u8..).zip(AUTO_DETECT_SCHEMES) {
        let (_, snapshot) = after(&[token(Token::Scheme, 0, arg)]);
        assert_eq!(
            screen(&snapshot)[0].as_bytes(),
            *scheme,
            "scheme {arg} is not on screen"
        );
    }
}

#[test]
fn every_line_break_moves_as_it_says() {
    for (arg, rows) in [(0, ["a", "b"]), (1, ["a", " b"]), (2, ["b", ""])] {
        let (_, snapshot) = after(&[text(b'a'), token(Token::LineBreak, 0, arg), text(b'b')]);
        let mut got = screen(&snapshot);
        got.resize(2, String::new());
        assert_eq!(got, rows, "break {arg}");
    }
}

#[test]
fn every_wide_character_takes_two_columns() {
    for arg in 0..4 {
        let (_, snapshot) = after(&[token(Token::Wide, 0, arg)]);
        assert_eq!(snapshot.visible_widths.first(), Some(&2), "wide {arg}");
    }
}

#[test]
fn every_combining_choice_changes_the_text_after_a_letter() {
    let (_, plain) = after(&[text(b'a')]);
    let mut seen = BTreeSet::from([screen(&plain)[0].clone()]);
    for arg in 0..6 {
        let (_, snapshot) = after(&[text(b'a'), token(Token::Combining, 0, arg)]);
        assert!(
            seen.insert(screen(&snapshot)[0].clone()),
            "combining {arg} left {:?}",
            screen(&snapshot)[0]
        );
    }
}

#[test]
fn every_style_changes_how_a_cell_looks() {
    let (_, plain) = after(&[text(b'x')]);
    for arg in 0..14 {
        // Style 0 resets, so it is seen against bold.
        let before: &[Operation] = if arg == 0 {
            &[token(Token::Style, 0, 1)]
        } else {
            &[]
        };
        let mut operations = before.to_vec();
        operations.extend([token(Token::Style, 0, arg), text(b'x')]);
        let (_, styled) = after(&operations);
        if arg == 0 {
            assert_eq!(look(&styled), look(&plain), "style 0 did not reset");
        } else {
            assert_ne!(look(&styled), look(&plain), "style {arg} did nothing");
        }
    }
}

#[test]
fn styled_cells_alternate() {
    let (_, snapshot) = after(&[token(Token::StyledCells, 3, 0)]);
    assert_eq!(screen(&snapshot)[0], "xxxxxxxx");
    assert!(snapshot.visible_tags.len() >= 8);
    assert_ne!(
        snapshot.visible_tags[0].colors,
        snapshot.visible_tags[1].colors
    );
}

#[test]
fn every_link_argument_opens_a_link_of_its_length() {
    for arg in 0..=u8::MAX {
        let (_, snapshot) = after(&[token(Token::LinkOpen, 0, arg), text(b'x')]);
        let link = link_at(&snapshot, 0).unwrap_or_else(|| panic!("no link for {arg}"));
        assert_eq!(link.url, link_url(arg, 0), "{arg}");
    }
}

#[test]
fn a_link_close_ends_the_link() {
    let (_, snapshot) = after(&[
        token(Token::LinkOpen, 0, 5),
        text(b'x'),
        token(Token::LinkClose, 0, 0),
        text(b'y'),
    ]);
    assert!(link_at(&snapshot, 0).is_some());
    assert_eq!(link_at(&snapshot, 1), None);
}

#[test]
fn linked_cells_carry_a_link_each_time_and_pairs_carry_two() {
    let (_, snapshot) = after(&[token(Token::LinkedCells, 2, 5)]);
    let links: Vec<_> = (0..4).map(|at| link_at(&snapshot, at).unwrap()).collect();
    assert!(links.iter().all(|link| link.url == link_url(5, 0)));
    assert_eq!(link_at(&snapshot, 4), None);

    let (_, snapshot) = after(&[token(Token::LinkPairCells, 2, 5)]);
    let urls: Vec<_> = (0..4)
        .map(|at| link_at(&snapshot, at).unwrap().url.clone())
        .collect();
    let (a, b) = (link_url(5, 0), link_url(5, 1));
    assert_eq!(urls, [a.clone(), b.clone(), a, b]);
}

#[test]
fn repeat_repeats_the_character_before_it() {
    let (_, snapshot) = after(&[text(b'y'), token(Token::Repeat, 3, 0)]);
    assert_eq!(screen(&snapshot)[0], "y".repeat(9));
}

#[test]
fn every_region_argument_sets_its_region_and_zero_clears_it() {
    let full = after(&[]).0.internal.handler.buffer().scroll_region();
    let cleared = after(&[token(Token::Region, 0, 5), token(Token::Region, 0, 0)]).0;
    assert_eq!(cleared.internal.handler.buffer().scroll_region(), full);
    for arg in 1..=u8::MAX {
        let top = 1 + usize::from(arg) % 4;
        let bottom = (2 + usize::from(arg) % 23).max(top + 1);
        let (emulator, _) = after(&[token(Token::Region, 0, arg)]);
        assert_eq!(
            emulator.internal.handler.buffer().scroll_region(),
            (top - 1, bottom - 1),
            "region {arg}"
        );
    }
}

#[test]
fn cursor_to_moves_the_cursor() {
    let (_, snapshot) = after(&[token(Token::CursorTo, 3, 4)]);
    assert_eq!((snapshot.cursor_pos.x, snapshot.cursor_pos.y), (7, 4));
}

#[test]
fn every_edit_argument_changes_the_screen_the_history_or_the_cursor() {
    // More rows than the screen, then the cursor among the text.
    let mut setup = Vec::new();
    for _ in 0..30 {
        setup.extend([
            text(b'a'),
            text(b'b'),
            text(b'c'),
            token(Token::LineBreak, 0, 0),
        ]);
    }
    setup.push(token(Token::CursorTo, 1, 11));
    let state = |operations: &[Operation]| {
        let (emulator, snapshot) = after(operations);
        (
            screen(&snapshot),
            emulator.internal.handler.buffer().rows().len(),
            (snapshot.cursor_pos.x, snapshot.cursor_pos.y),
        )
    };
    let before = state(&setup);
    for arg in 0..=u8::MAX {
        let mut operations = setup.clone();
        operations.push(token(Token::Edit, 0, arg));
        assert_ne!(state(&operations), before, "edit {arg} did nothing");
    }
}

#[test]
fn every_line_size_is_set_on_the_cursor_row() {
    for (arg, width) in [
        (0, LineWidth::Normal),
        (1, LineWidth::DoubleWidth),
        (2, LineWidth::DoubleHeightTop),
        (3, LineWidth::DoubleHeightBottom),
    ] {
        // Normal is seen on a double row.
        let (_, snapshot) = after(&[
            text(b'x'),
            token(Token::LineSize, 0, 1),
            token(Token::LineSize, 0, arg),
        ]);
        assert_eq!(snapshot.visible_line_widths.first(), Some(&width), "{arg}");
    }
}

#[test]
fn every_screen_choice_switches_or_resets() {
    let alternate = [text(b'x'), token(Token::Screen, 0, 0)];
    assert_eq!(after(&alternate).1.active_screen, BufferType::Alternate);

    let back = [
        text(b'x'),
        token(Token::Screen, 0, 0),
        token(Token::Screen, 0, 1),
    ];
    let (_, snapshot) = after(&back);
    assert_eq!(snapshot.active_screen, BufferType::Primary);
    assert_eq!(screen(&snapshot)[0], "x");

    let soft = [token(Token::Region, 0, 5), token(Token::Screen, 0, 2)];
    let full = after(&[]).0.internal.handler.buffer().scroll_region();
    assert_eq!(
        after(&soft).0.internal.handler.buffer().scroll_region(),
        full
    );

    let (_, snapshot) = after(&[text(b'x'), token(Token::Screen, 0, 3)]);
    assert_eq!(screen(&snapshot)[0], "");
}

#[test]
fn every_block_scale_draws_a_block() {
    for arg in 0..3 {
        let (_, snapshot) = after(&[token(Token::Block, 0, arg)]);
        let spans = snapshot.multicells();
        assert!(!spans.is_empty(), "block {arg}");
    }
}

#[test]
fn draw_ends_a_step_and_scroll_shows_history() {
    let lines = token(Token::LineBreak, 6, 0);
    assert_eq!(
        decode(&[0, 0, 0, Token::Draw.byte(), 0, 0, 1, 0, 0])
            .unwrap()
            .steps
            .len(),
        2
    );
    let (_, snapshot) = after(&[lines, token(Token::Scroll, 3, 0)]);
    assert_eq!(snapshot.scroll_offset, 8);
    let (_, snapshot) = after(&[
        lines,
        token(Token::Scroll, 3, 0),
        token(Token::Scroll, 3, 1),
    ]);
    assert_eq!(snapshot.scroll_offset, 0);
}

#[test]
fn every_resize_argument_resizes_the_grid() {
    for arg in 0..=u8::MAX {
        let (_, snapshot) = after(&[token(Token::Resize, 0, arg)]);
        assert_eq!(
            (snapshot.term_width, snapshot.term_height),
            (
                COLUMN_CHOICES[usize::from(arg) % COLUMN_CHOICES.len()],
                ROW_CHOICES[usize::from(arg / 8) % ROW_CHOICES.len()]
            ),
            "resize {arg}"
        );
    }
}

#[test]
fn idle_compresses_the_history() {
    let lines = token(Token::LineBreak, 6, 0);
    let held = |operations: &[Operation]| {
        after(operations)
            .0
            .internal
            .handler
            .buffer()
            .heap_bytes()
            .blocks_bytes
    };
    assert_eq!(held(&[lines]), 0);
    assert!(held(&[lines, token(Token::Idle, 0, 0)]) > 0);
}

#[test]
fn every_margin_argument_sets_margins_and_zero_turns_the_mode_off() {
    for (header, columns) in (0_u8..).zip(COLUMN_CHOICES) {
        for arg in 0..=u8::MAX {
            let data = [header, 0, 0, Token::Margins.byte(), 0, arg];
            let (emulator, _) = run(&data);
            let buffer = emulator.internal.handler.buffer();
            let (left, right) = buffer.left_right_margins();
            if arg == 0 {
                assert_eq!(buffer.is_declrmm_enabled(), Declrmm::Disabled);
                continue;
            }
            assert_eq!(buffer.is_declrmm_enabled(), Declrmm::Enabled, "{arg}");
            let asked = margin_columns(arg, columns);
            assert_eq!((left + 1, right + 1), asked, "{columns} columns, {arg}");
        }
    }
    let (emulator, _) = after(&[token(Token::Margins, 0, 1), token(Token::Margins, 0, 0)]);
    let buffer = emulator.internal.handler.buffer();
    assert_eq!(buffer.is_declrmm_enabled(), Declrmm::Disabled);
    assert_eq!(buffer.left_right_margins(), (0, 79));
}

#[test]
fn margins_fit_the_grid_a_resize_left() {
    // Margin argument 42 starts at column 11 on 80, which a narrower grid would
    // refuse. Resize arguments 1 and 2 are 2 and 10 columns. On 2 a refused
    // pair leaves what an accepted one sets, so only 10 tells them apart.
    for (resize, columns, margins) in [(1, 2, (0, 1)), (2, 10, (4, 8))] {
        let (emulator, snapshot) = after(&[
            token(Token::Resize, 0, resize),
            token(Token::Margins, 0, 42),
        ]);
        assert_eq!(snapshot.term_width, columns);
        let buffer = emulator.internal.handler.buffer();
        assert_eq!(buffer.is_declrmm_enabled(), Declrmm::Enabled);
        assert_eq!(buffer.left_right_margins(), margins);
    }
}

#[test]
fn the_margin_shapes_are_wide_half_and_narrow() {
    for columns in COLUMN_CHOICES {
        let widths = |shape: u8| {
            (0..=u8::MAX)
                .filter(|arg| *arg != 0 && arg.wrapping_sub(1) % 4 == shape)
                .map(|arg| {
                    let (left, right) = margin_columns(arg, columns);
                    assert!(1 <= left && left < right && right <= columns, "{arg}");
                    right - left + 1
                })
                .collect::<BTreeSet<_>>()
        };
        let at_least_two = |width: usize| width.max(2);
        assert_eq!(
            widths(0),
            BTreeSet::from([columns, columns - 1, columns - 2].map(at_least_two)),
            "{columns}"
        );
        assert_eq!(widths(1), BTreeSet::from([at_least_two(columns / 2)]));
        assert_eq!(widths(2), BTreeSet::from([at_least_two(columns / 2 + 1)]));
        let narrow = (2..=5).map(|width: usize| width.min(columns)).collect();
        assert_eq!(widths(3), narrow, "{columns}");
    }
}

/// The test above of what each token does. A new token does not compile here
/// until it has one.
fn effect_test(token: Token) -> fn() {
    match token {
        Token::Scheme => every_scheme_is_written,
        Token::LineBreak => every_line_break_moves_as_it_says,
        Token::Wide => every_wide_character_takes_two_columns,
        Token::Combining => every_combining_choice_changes_the_text_after_a_letter,
        Token::Style => every_style_changes_how_a_cell_looks,
        Token::StyledCells => styled_cells_alternate,
        Token::LinkOpen => every_link_argument_opens_a_link_of_its_length,
        Token::LinkClose => a_link_close_ends_the_link,
        Token::LinkedCells | Token::LinkPairCells => {
            linked_cells_carry_a_link_each_time_and_pairs_carry_two
        }
        Token::Repeat => repeat_repeats_the_character_before_it,
        Token::Region => every_region_argument_sets_its_region_and_zero_clears_it,
        Token::CursorTo => cursor_to_moves_the_cursor,
        Token::Edit => every_edit_argument_changes_the_screen_the_history_or_the_cursor,
        Token::LineSize => every_line_size_is_set_on_the_cursor_row,
        Token::Screen => every_screen_choice_switches_or_resets,
        Token::Block => every_block_scale_draws_a_block,
        Token::Draw | Token::Scroll => draw_ends_a_step_and_scroll_shows_history,
        Token::Resize => every_resize_argument_resizes_the_grid,
        Token::Idle => idle_compresses_the_history,
        Token::Margins => every_margin_argument_sets_margins_and_zero_turns_the_mode_off,
    }
}

#[test]
fn every_token_has_an_effect_test() {
    for &token in NAMED_TOKENS {
        effect_test(token)();
    }
}
