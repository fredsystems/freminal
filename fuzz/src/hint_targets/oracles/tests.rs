//! Each oracle passes what `find_hints` and `presences` answer, and fires on an
//! answer tampered with by hand.

use std::fmt::Write as _;
use std::sync::Arc;

use freminal_buffer::row::RowJoin;
use freminal_common::buffer_states::url::Url;
use freminal_terminal_emulator::hints::{HintSearch, HintTargets, find_hints, presences};
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;

use super::*;

use HintPresence::{Gone, Shown};

fn snapshot(width: usize, output: &str) -> TerminalSnapshot {
    let (mut emulator, _replies) = TerminalEmulator::new_headless(None);
    emulator.handle_resize_event(width, 6, 8, 16);
    emulator.handle_incoming_data(output.as_bytes());
    emulator.build_snapshot()
}

fn link(address: &str, text: &str) -> String {
    format!("\x1b]8;;{address}\x1b\\{text}\x1b]8;;\x1b\\")
}

/// A number, a link and an address, on two lines.
fn mixed() -> (TerminalSnapshot, HintTargets) {
    let snap = snapshot(
        40,
        &format!("1234 {}\r\n10.0.0.1 x", link("http://a.b/", "docs")),
    );
    let found = find_hints(&snap);
    assert_eq!(found.targets.len(), 3, "setup");
    (snap, found)
}

fn judged(snap: &TerminalSnapshot, targets: &[HintTarget]) -> Result<(), Violation> {
    check_found(&Screen::read(snap), targets).map(drop)
}

/// The violation after `tamper` changed the targets of [`mixed`].
fn tampered(tamper: impl FnOnce(&mut Vec<HintTarget>)) -> Violation {
    let (snap, found) = mixed();
    let mut targets = found.targets;
    tamper(&mut targets);
    judged(&snap, &targets).unwrap_err()
}

#[test]
fn what_is_found_passes() {
    let (snap, found) = mixed();
    assert_eq!(judged(&snap, &found.targets), Ok(()));
}

#[test]
fn what_is_found_across_rows_blocks_and_wide_text_passes() {
    for output in [
        "abcdef 123456789012",
        "\x1b]66;w=7;x 1234 y\x1b\\ 4321\u{301} \u{6f22} 5678",
        "\x1b#6 1234567890",
        &link("http://a.b/x", "a link that wraps over rows"),
        "http://a.b/pppppppppp 2001:db8::1 fe80::1%eth0 abc1234",
    ] {
        let snap = snapshot(10, output);
        let found = find_hints(&snap);
        assert!(!found.targets.is_empty(), "{output:?}");
        assert_eq!(judged(&snap, &found.targets), Ok(()), "{output:?}");
    }
}

/// A block three columns wide that does not fit in the two left on its row
/// moves whole, so the text runs on past a gap of two.
#[test]
fn a_link_over_blocks_that_leave_two_columns_at_the_wrap_passes() {
    let snap = snapshot(8, &link("http://a.b/", "\x1b]66;s=3;abc\x1b\\"));
    let found = find_hints(&snap);
    // `c` moved to the next row of blocks, and the lower rows of `ab` end two
    // columns short.
    assert_eq!(found.targets.len(), 2);
    assert_eq!(found.targets[1].shown, "c");
    assert_eq!(judged(&snap, &found.targets), Ok(()));
}

/// The answer for what is found in `output` when the plain reading is then
/// told that the line goes on past the window, above or below it.
fn cut(output: &str, side: Side) -> Result<(), Violation> {
    let snap = snapshot(20, output);
    let targets = find_hints(&snap).targets;
    assert_eq!(targets.len(), 1, "setup: {output:?}");
    let mut screen = Screen::read(&snap);
    match side {
        Side::Above => screen.rows[0].join = RowJoin::ContinueLogicalLine,
        Side::Below => {
            screen.rows.truncate(1);
            screen.below = RowJoin::ContinueLogicalLine;
        }
    }
    check_found(&screen, &targets).map(drop)
}

#[derive(Clone, Copy, Debug)]
enum Side {
    Above,
    Below,
}

#[test]
fn a_target_that_touches_an_edge_its_line_goes_past_is_a_violation() {
    let violation = Err(Violation::CutOff { target: 0 });
    for (output, side) in [
        ("1234 x", Side::Above),
        ("x 1234", Side::Below),
        ("http://a.b/ x", Side::Above),
        ("x http://a.b/", Side::Below),
    ] {
        assert_eq!(cut(output, side), violation, "{output:?} {side:?}");
    }
    // The text of a link is its address, padded with blanks or not.
    let own = link("http://a.b/", "http://a.b/");
    assert_eq!(cut(&format!("{own} x"), Side::Above), violation);
    assert_eq!(cut(&format!("x {own}"), Side::Below), violation);
}

#[test]
fn a_target_that_a_blank_parts_from_the_edge_passes() {
    for (output, side) in [
        ("x 1234", Side::Above),
        ("1234 x", Side::Below),
        ("x http://a.b/", Side::Above),
        ("http://a.b/ x", Side::Below),
        // The blank is inside the cell of a block.
        ("\x1b]66;w=7;x 1234\x1b\\", Side::Above),
    ] {
        assert_eq!(cut(output, side), Ok(()), "{output:?} {side:?}");
    }
}

#[test]
fn a_link_that_shows_other_text_may_be_cut_off() {
    let other = link("http://a.b/", "docs");
    assert_eq!(cut(&other, Side::Above), Ok(()));
    assert_eq!(cut(&other, Side::Below), Ok(()));
}

#[test]
fn rows_that_do_not_join_part_a_target_from_the_edge() {
    // The second row does not continue the first as far as its text goes: the
    // first ends short of the edge.
    let snap = snapshot(20, "ab\r\n1234");
    let targets = find_hints(&snap).targets;
    let mut screen = Screen::read(&snap);
    screen.rows[0].join = RowJoin::ContinueLogicalLine;
    screen.rows[1].join = RowJoin::ContinueLogicalLine;
    assert_eq!(check_found(&screen, &targets).map(drop), Ok(()));
    screen.rows[0].wrap_column = 2;
    assert_eq!(
        check_found(&screen, &targets).map(drop),
        Err(Violation::CutOff { target: 0 })
    );
}

#[test]
fn a_link_that_begins_or_ends_with_a_blank_is_a_violation() {
    let snap = snapshot(40, &link("http://a.b/", " docs "));
    let found = find_hints(&snap).targets;
    assert_eq!(found[0].shown, "docs");
    for (start, end, shown) in [(0, 5, " docs"), (1, 6, "docs ")] {
        let mut targets = found.clone();
        targets[0].cells[0].columns = start..end;
        shown.clone_into(&mut targets[0].shown);
        assert_eq!(
            judged(&snap, &targets),
            Err(Violation::BlankEdge { target: 0 }),
            "{shown:?}"
        );
    }
}

#[test]
fn more_targets_than_the_limit_is_a_violation() {
    let violation = tampered(|targets| {
        let one = targets[0].clone();
        targets.resize(MAX_HINT_TARGETS + 1, one);
    });
    assert_eq!(
        violation,
        Violation::TooMany {
            found: MAX_HINT_TARGETS + 1
        }
    );
}

#[test]
fn a_target_with_nothing_is_a_violation() {
    assert_eq!(
        tampered(|t| t[0].cells.clear()),
        Violation::Empty { target: 0 }
    );
    assert_eq!(
        tampered(|t| t[1].shown.clear()),
        Violation::Empty { target: 1 }
    );
}

#[test]
fn a_row_that_is_not_in_the_window_is_a_violation() {
    let violation = tampered(|t| t[0].cells[0].row = t[0].cells[0].row.saturating_add(100));
    assert_eq!(violation, Violation::OutsideWindow { target: 0 });
}

#[test]
fn columns_off_by_one_are_a_violation() {
    // Past the end of the row's cells.
    let past = tampered(|t| t[0].cells[0].columns.end += 100);
    assert_eq!(past, Violation::NotCells { target: 0 });
    // One cell too many or too few changes the text.
    let long = tampered(|t| t[0].cells[0].columns.end += 1);
    assert_eq!(long, Violation::Text { target: 0 });
    let short = tampered(|t| t[0].cells[0].columns.end -= 1);
    assert_eq!(short, Violation::Text { target: 0 });
    let early = tampered(|t| t[2].cells[0].columns.start += 1);
    assert_eq!(early, Violation::Text { target: 2 });
}

#[test]
fn half_a_wide_glyph_is_a_violation() {
    let snap = snapshot(40, &link("http://a.b/", "\u{6f22}\u{6f22}"));
    let mut targets = find_hints(&snap).targets;
    targets[0].cells[0].columns.start = 1;
    assert_eq!(
        judged(&snap, &targets),
        Err(Violation::NotCells { target: 0 })
    );
}

#[test]
fn rows_that_are_not_one_line_are_a_violation() {
    // Soft-wrapped rows with a column of the upper one left out of the target.
    let wrapped = snapshot(10, "      1234567890");
    let mut short = find_hints(&wrapped).targets;
    short[0].cells[0].columns.end -= 1;
    "123567890".clone_into(&mut short[0].shown);
    short[0].content = HintContent::Text("123567890".into());
    assert_eq!(
        judged(&wrapped, &short),
        Err(Violation::BrokenLine { target: 0 })
    );

    // A number on each of two lines, joined by hand.
    let snap = snapshot(10, "      1234\r\n5678");
    let mut targets = find_hints(&snap).targets;
    let lower = targets.pop().unwrap().cells;
    targets[0].cells.extend(lower);
    "12345678".clone_into(&mut targets[0].shown);
    targets[0].content = HintContent::Text("12345678".into());
    assert_eq!(
        judged(&snap, &targets),
        Err(Violation::BrokenLine { target: 0 })
    );
}

#[test]
fn targets_out_of_order_or_sharing_a_cell_are_violations() {
    assert_eq!(tampered(|t| t.swap(0, 1)), Violation::Order { target: 1 });
    assert_eq!(
        tampered(|t| {
            let one = t[0].clone();
            t.insert(1, one);
        }),
        Violation::Order { target: 1 }
    );
}

#[test]
fn a_text_that_is_not_that_of_the_cells_is_a_violation() {
    let detected = tampered(|t| {
        "1235".clone_into(&mut t[0].shown);
        t[0].content = HintContent::Text("1235".into());
    });
    assert_eq!(detected, Violation::Text { target: 0 });
    let picked = tampered(|t| t[0].content = HintContent::Text("9999".into()));
    assert_eq!(picked, Violation::Text { target: 0 });
    let linked = tampered(|t| "doc".clone_into(&mut t[1].shown));
    assert_eq!(linked, Violation::Text { target: 1 });
}

#[test]
fn a_detected_target_that_is_not_what_its_kind_says_is_a_violation() {
    let violation = tampered(|t| t[0].kind = HintTargetKind::Detected(HintKind::Ipv4));
    assert_eq!(violation, Violation::Kind { target: 0 });
    let content = tampered(|t| t[0].kind = HintTargetKind::Link);
    assert_eq!(content, Violation::Kind { target: 0 });
}

#[test]
fn each_kind_is_told_from_what_it_is_not() {
    for (kind, yes, no) in [
        (HintKind::Ipv4, "10.0.0.1", "10.0.0.256"),
        (HintKind::Ipv6, "fe80::1%eth0", "fe80::1%"),
        (HintKind::Ipv6, "2001:db8::1", "2001:db8:::"),
        (HintKind::Hash, "abc1234", "abC1234"),
        (HintKind::Hash, "0123abc", "012abc"),
        (HintKind::Hash, "a111111", "1111111"),
        (HintKind::Number, "1234", "123"),
        (HintKind::Number, "1234", "12a4"),
    ] {
        assert!(is_of_kind(kind, yes), "{kind:?} {yes}");
        assert!(!is_of_kind(kind, no), "{kind:?} {no}");
    }
}

#[test]
fn a_link_on_a_detected_target_or_another_link_on_a_link_is_a_violation() {
    let other = tampered(|t| {
        t[1].content = HintContent::Address(Arc::new(Url::new(None, "http://c.d/".into())));
    });
    assert_eq!(other, Violation::Link { target: 1 });
    // The number's cells given to a detected target that is the link's text.
    let snap = snapshot(40, &format!("1234 {}", link("http://a.b/", "5678")));
    let found = find_hints(&snap);
    let mut targets = found.targets;
    targets[1].kind = HintTargetKind::Detected(HintKind::Number);
    targets[1].content = HintContent::Text("5678".into());
    assert_eq!(judged(&snap, &targets), Err(Violation::Link { target: 1 }));
}

/// The targets of `before`, and what `answers` for them on `after` is judged.
fn followed(before: &str, after: &str, answers: &[HintPresence]) -> Result<(), Violation> {
    let first = snapshot(40, before);
    let targets = find_hints(&first).targets;
    let origins = check_found(&Screen::read(&first), &targets).unwrap();
    let later = snapshot(40, after);
    check_presences(&Screen::read(&later), &targets, &origins, answers)
}

#[test]
fn the_answers_of_presences_pass_on_a_changed_screen() {
    let before = format!("1234 {} 10.0.0.1", link("http://a.b/", "docs"));
    let first = snapshot(40, &before);
    let targets = find_hints(&first).targets;
    let origins = check_found(&Screen::read(&first), &targets).unwrap();
    for after in [
        before.as_str(),
        "1234",
        &format!("1235 {} 10.0.0.1", link("http://c.d/", "docs")),
        "",
    ] {
        let later = snapshot(40, after);
        let answers = presences(&targets, &later);
        assert_eq!(
            check_presences(&Screen::read(&later), &targets, &origins, &answers),
            Ok(()),
            "{after:?}"
        );
    }
}

#[test]
fn shown_of_other_text_or_another_link_is_a_violation() {
    let not = |target| Err(Violation::ShownButNot { target });
    assert_eq!(followed("1234", "1235", &[Shown]), not(0));
    assert_eq!(followed("1234", "", &[Shown]), not(0));
    // The same text under another address.
    assert_eq!(
        followed(
            &link("http://a.b/", "docs"),
            &link("http://c.d/", "docs"),
            &[Shown]
        ),
        not(0)
    );
    // A link now on detected text.
    assert_eq!(
        followed("1234", &link("http://a.b/", "1234"), &[Shown]),
        not(0)
    );
    // A combining mark added to the last cell.
    assert_eq!(followed("1234", "1234\u{301}", &[Shown]), not(0));
}

#[test]
fn gone_of_a_target_that_is_still_there_is_a_violation() {
    assert_eq!(
        followed("1234", "1234 5678", &[Gone]),
        Err(Violation::GoneButThere { target: 0 })
    );
}

#[test]
fn either_answer_passes_when_only_the_rest_of_a_block_changed() {
    let before = "\x1b]66;w=8;x 1234 y\x1b\\";
    let after = "\x1b]66;w=8;z 1234 y\x1b\\";
    for answer in [Shown, Gone] {
        assert_eq!(followed(before, after, &[answer]), Ok(()), "{answer:?}");
    }
}

/// `cells` cells of one link, each under a copy of its own of a long address.
fn resent(cells: usize) -> String {
    let address = format!("http://a.b/{}", "p".repeat(8_000));
    let mut out = String::new();
    for cell in 0..cells {
        let colour = 31 + cell % 2;
        write!(out, "\x1b[{colour}m\x1b]8;;{address}\x1b\\x").unwrap();
    }
    out.push_str("\x1b]8;;\x1b\\");
    out
}

#[test]
fn a_target_that_no_longer_fits_its_cells_still_counts_toward_the_limit() {
    let address = format!("http://a.b/{}", "p".repeat(8_000));
    let second = format!("\x1b[3;1H{}", link("http://a.b/", "docs"));
    let first = snapshot(
        2_000,
        &format!("{}{second}", link(&address, &"x".repeat(1_100))),
    );
    let targets = find_hints(&first).targets;
    let origins = check_found(&Screen::read(&first), &targets).unwrap();
    // A copy for every cell, and a wide glyph over the last column of the
    // first target. The second link is sent again, as it was.
    let later = snapshot(
        2_000,
        &format!("{}\x1b[1;1100H\u{6f22}{second}", resent(1_099)),
    );
    let answers = presences(&targets, &later);
    assert_eq!(answers, [Gone, Gone]);
    let screen = Screen::read(&later);
    assert!(address_limit_reachable(&screen, &targets));
    assert_eq!(
        check_presences(&screen, &targets, &origins, &answers),
        Ok(())
    );
}

#[test]
fn gone_passes_only_when_the_copies_on_the_screen_can_pass_the_limit() {
    let address = format!("http://a.b/{}", "p".repeat(8_000));
    let first = snapshot(2_000, &link(&address, &"x".repeat(1_100)));
    let targets = find_hints(&first).targets;
    let screen = Screen::read(&first);
    let origins = check_found(&screen, &targets).unwrap();
    // One copy, however long the address and however many the cells.
    assert!(!address_limit_reachable(&screen, &targets));
    assert_eq!(
        check_presences(&screen, &targets, &origins, &[Gone]),
        Err(Violation::GoneButThere { target: 0 })
    );
    // A copy for every cell, over the limit.
    let later = snapshot(2_000, &resent(1_100));
    let screen = Screen::read(&later);
    assert!(address_limit_reachable(&screen, &targets));
    assert_eq!(
        check_presences(&screen, &targets, &origins, &[Gone]),
        Ok(())
    );
}

/// The answer for what is found in `output` once `tamper` has changed it.
fn complete(output: &str, tamper: impl FnOnce(&mut HintTargets)) -> Result<(), Violation> {
    let snap = snapshot(40, output);
    let mut found = find_hints(&snap);
    tamper(&mut found);
    check_complete(&Screen::read(&snap), &found)
}

#[test]
fn what_is_found_is_complete() {
    for output in [
        "1234 10.0.0.1 x",
        "docs 1234",
        &link("http://a.b/", "  docs  "),
        "\x1b]66;w=7;1111 2222\x1b\\",
        "ab\x1b]66;w=7;x 1234\x1b\\",
        "999999999999999999999999999999999999999999999999999999999999999999 x",
    ] {
        assert_eq!(complete(output, |_| {}), Ok(()), "{output:?}");
    }
}

#[test]
fn a_link_or_a_word_that_is_missing_is_a_violation() {
    let output = format!("1234 {} 10.0.0.1", link("http://a.b/", "docs"));
    for (gone, violation) in [
        (0, Violation::WordMissed { row: 0, column: 0 }),
        (1, Violation::LinkMissed { row: 0, column: 5 }),
        (2, Violation::WordMissed { row: 0, column: 10 }),
    ] {
        let answer = complete(&output, |found| {
            found.targets.remove(gone);
        });
        assert_eq!(answer, Err(violation), "{gone}");
    }
}

#[test]
fn complete_of_something_left_out_is_a_violation() {
    let said = |found: &mut HintTargets| found.search = HintSearch::Complete;
    // A match that shares its cell with an earlier one.
    let shared = "\x1b]66;w=7;1111 2222\x1b\\";
    assert_eq!(complete(shared, said), Err(Violation::SaidComplete));
    // A row of more bytes than are searched.
    let long = format!("1111 a{}\x1b[200b", "\u{301}".repeat(127));
    assert_eq!(complete(&long, said), Err(Violation::SaidComplete));
}

#[test]
fn an_answer_missing_is_a_violation() {
    assert_eq!(
        followed("1234", "1234", &[]),
        Err(Violation::Answers {
            asked: 1,
            answered: 0
        })
    );
}

#[test]
fn presence_items_count_the_cells_walked_and_the_text() {
    let snap = snapshot(40, "ab 1234");
    let targets = find_hints(&snap).targets;
    // One for the target, the seven cells up to its end, and its four bytes.
    assert_eq!(presence_items(&Screen::read(&snap), &targets), 1 + 7 + 4);
}
