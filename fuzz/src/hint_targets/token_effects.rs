//! Every token of this format's own, and every choice within one, does what it
//! is for. The tokens shared with `consumer_work` are tested there; here they
//! are only held to send what it sends.

use freminal_buffer::hint_detect::HintKind;
use freminal_terminal_emulator::hints::{HintContent, HintTargetKind, HintTargets, find_hints};

use crate::consumer_work::input as shared;
use crate::hint_targets::input::{
    Action, CLEARED_CELLS_PER_BYTE, COLUMN_CHOICES, EXPANDED_CAP, EXTRA_ROW_CHOICES, MARGIN_WEIGHT,
    MAX_STEPS, NAMED_TOKENS, ROW_CHOICES, SAMPLES, SCROLL_CHARGE, SIZES, THICK_MARKS, Token,
    decode, token_count,
};
use crate::hint_targets::session::snapshots;

/// An input with the default header and `operations`.
fn input(operations: &[[u8; 3]]) -> Vec<u8> {
    [0, 0, 0]
        .into_iter()
        .chain(operations.iter().flatten().copied())
        .collect()
}

fn sent(operations: &[[u8; 3]]) -> Vec<u8> {
    let plan = decode(&input(operations)).unwrap();
    assert_eq!(plan.steps.len(), 1, "{:?}", plan.steps);
    plan.steps.into_iter().next().unwrap().bytes
}

/// What is found after the input of `operations`.
fn found(operations: &[[u8; 3]]) -> HintTargets {
    let plan = decode(&input(operations)).unwrap();
    let mut last = None;
    let done: Result<(), ()> = snapshots(&plan, |_, snapshot| {
        last = Some(find_hints(snapshot));
        Ok(())
    });
    done.unwrap();
    last.unwrap()
}

#[test]
fn a_header_alone_is_one_empty_step_and_less_is_nothing() {
    assert_eq!(decode(&[0, 0]), None);
    let plan = decode(&[0, 0, 0]).unwrap();
    assert_eq!((plan.columns, plan.rows, plan.scrollback), (80, 24, 4_000));
    assert_eq!(plan.steps.len(), 1);
    assert_eq!(plan.steps[0].bytes, [] as [u8; 0]);
    let plan = decode(&[5, 5, 1]).unwrap();
    assert_eq!((plan.columns, plan.rows, plan.scrollback), (400, 100, 100));
}

#[test]
fn every_byte_is_a_token() {
    assert_eq!(usize::from(token_count()), 95 + NAMED_TOKENS.len());
    for byte in 0..=u8::MAX {
        assert!(decode(&input(&[[byte, 1, 1]])).is_some());
    }
    for &token in NAMED_TOKENS {
        assert_eq!(
            decode(&input(&[[token.byte() + token_count(), 1, 1]])),
            decode(&input(&[[token.byte(), 1, 1]])),
            "{token:?}"
        );
    }
}

/// A shared token, and the printable characters, send what `consumer_work`
/// sends for them.
#[test]
fn shared_tokens_send_what_they_send_in_consumer_work() {
    let pairs = [
        (Token::LineBreak, shared::Token::LineBreak),
        (Token::Wide, shared::Token::Wide),
        (Token::Combining, shared::Token::Combining),
        (Token::Style, shared::Token::Style),
        (Token::StyledCells, shared::Token::StyledCells),
        (Token::LinkOpen, shared::Token::LinkOpen),
        (Token::LinkClose, shared::Token::LinkClose),
        (Token::LinkedCells, shared::Token::LinkedCells),
        (Token::LinkPairCells, shared::Token::LinkPairCells),
        (Token::Repeat, shared::Token::Repeat),
        (Token::Region, shared::Token::Region),
        (Token::CursorTo, shared::Token::CursorTo),
        (Token::Edit, shared::Token::Edit),
        (Token::LineSize, shared::Token::LineSize),
        (Token::Screen, shared::Token::Screen),
        (Token::Block, shared::Token::Block),
        (Token::Margins, shared::Token::Margins),
    ];
    for (mine, theirs) in pairs {
        for arg in [0, 1, 5, 42] {
            let there = shared::decode(&input(&[[theirs.byte(), 3, arg]])).unwrap();
            assert_eq!(
                sent(&[[mine.byte(), 3, arg]]),
                there.steps[0].bytes,
                "{mine:?} {arg}"
            );
        }
    }
    assert_eq!(sent(&[[b'a' - b' ', 2, 0]]), b"aaaa");
}

#[test]
fn every_sample_is_a_target_and_the_high_bit_runs_copies_together() {
    let kinds: Vec<HintTargetKind> = (0..u8::try_from(SAMPLES.len()).unwrap())
        .map(|arg| {
            let found = found(&[[Token::Sample.byte(), 1, arg]]);
            let shown: Vec<&str> = found.targets.iter().map(|t| t.shown.as_str()).collect();
            assert_eq!(shown, [SAMPLES[usize::from(arg)]; 2], "{arg}");
            found.targets[0].kind
        })
        .collect();
    for kind in [
        HintKind::Ipv4,
        HintKind::Ipv6,
        HintKind::Hash,
        HintKind::Number,
    ] {
        assert!(kinds.contains(&HintTargetKind::Detected(kind)), "{kind:?}");
    }
    assert!(kinds.contains(&HintTargetKind::Link));
    assert_eq!(sent(&[[Token::Sample.byte(), 1, 0x88]]), b"12341234");
}

#[test]
fn every_size_puts_a_sample_in_a_block() {
    for size in 0..u8::try_from(SIZES.len()).unwrap() {
        let plan = decode(&input(&[[Token::Sized.byte(), 0, size * 16 + 8]])).unwrap();
        let mut blocks = 0;
        let done: Result<(), ()> = snapshots(&plan, |_, snapshot| {
            blocks = snapshot.multicells().len();
            Ok(())
        });
        done.unwrap();
        assert!(blocks > 0, "size {size}");
    }
    let found = found(&[[Token::Sized.byte(), 0, 8]]);
    assert_eq!(found.targets[0].shown, "1234");
}

#[test]
fn the_choices_past_the_samples_put_two_targets_in_one_block() {
    let first = u8::try_from(SAMPLES.len()).unwrap();
    for choice in first..16 {
        let pair = usize::from(choice - first);
        let sent = sent(&[[Token::Sized.byte(), 0, choice]]);
        let text = format!(";{} {}\x1b\\", SAMPLES[pair], SAMPLES[pair + 4]);
        assert!(sent.ends_with(text.as_bytes()), "{choice}");
        // Only the first of two matches in one cell is kept.
        let found = found(&[[Token::Sized.byte(), 0, choice]]);
        assert_eq!(found.targets.len(), 1, "{choice}");
        assert_eq!(found.targets[0].shown, SAMPLES[pair]);
    }
}

#[test]
fn links_with_an_id_differ_in_the_id_or_in_the_address() {
    for (arg, ids, addresses) in [
        (0, ["a", "b"], ["a", "a"]),
        (1, ["b", "a"], ["a", "a"]),
        (2, ["a", "a"], ["a", "b"]),
        (3, ["a", "a"], ["b", "a"]),
    ] {
        let found = found(&[[Token::IdLinks.byte(), 0, arg]]);
        let links: Vec<(String, String)> = found
            .targets
            .iter()
            .map(|target| {
                let HintContent::Address(url) = &target.content else {
                    panic!("{arg}: a link");
                };
                (url.id.clone().unwrap_or_default(), url.url.clone())
            })
            .collect();
        let wanted = [0, 1].map(|at| (ids[at].to_owned(), format!("http://a.b/{}", addresses[at])));
        assert_eq!(links, wanted, "{arg}");
    }
}

#[test]
fn blocks_between_margins_are_charged_by_the_rows_they_can_scroll() {
    // A block of scale 3 holding two targets.
    let block = [Token::Sized.byte(), 12, 0x2c];
    let margins = [Token::Margins.byte(), 0, 4];
    let off = [Token::Margins.byte(), 0, 0];
    let shared = [Token::Block.byte(), 12, 1];
    let sent = |operations: &[[u8; 3]]| sent(operations).len();
    let free = sent(&[block]);
    assert!(free > EXPANDED_CAP / 2, "{free}");
    assert!(sent(&[margins, block]) < EXPANDED_CAP / SCROLL_CHARGE);
    assert!(sent(&[margins, off, block]) > EXPANDED_CAP / 2);
    assert!(sent(&[margins, shared]) < sent(&[shared]));
    // Plain output counts more than its bytes too.
    let line_feeds = [Token::LineBreak.byte(), 12, 1];
    let between: Vec<[u8; 3]> = std::iter::once(margins)
        .chain(std::iter::repeat_n(line_feeds, 20))
        .collect();
    assert!(sent(&between) <= EXPANDED_CAP / MARGIN_WEIGHT);
}

#[test]
fn clearing_the_screen_is_charged_by_the_cells_of_the_grid() {
    // How often `sequence` is sent, on the grid of `header`, by an input that
    // asks for it in nearly all of its operations.
    let times = |header: [u8; 3], operation: [u8; 3], sequence: &str| {
        let data: Vec<u8> = header
            .into_iter()
            .chain(std::iter::repeat_n(operation, 20_000).flatten())
            .collect();
        let bytes = decode(&data).unwrap().steps.swap_remove(0).bytes;
        String::from_utf8(bytes).unwrap().matches(sequence).count()
    };
    let (large, small) = ([5, 5, 0], [0, 0, 0]);
    let enter = [Token::Screen.byte(), 12, 0];
    let erase = [Token::Edit.byte(), 0, 0x22];
    for (operation, sequence) in [(enter, "\x1b[?1049h"), (erase, "\x1b[2J")] {
        let charge = 400 * 100 / CLEARED_CELLS_PER_BYTE;
        let at_most = EXPANDED_CAP / (charge + sequence.len());
        assert_eq!(times(large, operation, sequence), at_most, "{sequence:?}");
        assert!(at_most > 100, "{sequence:?}");
        assert!(
            times(small, operation, sequence) > 5 * at_most,
            "{sequence:?}"
        );
    }
    // Leaving the screen, and erasing only the scrollback, are not charged.
    let leave = [Token::Screen.byte(), 12, 1];
    assert!(times(large, leave, "\x1b[?1049l") > EXPANDED_CAP / 10);
    let scrollback = [Token::Edit.byte(), 0, 0x38];
    assert!(times(large, scrollback, "\x1b[3J") > EXPANDED_CAP / 5);
}

#[test]
fn every_thick_cell_has_its_bytes() {
    for (arg, marks) in (0_u8..).zip(THICK_MARKS) {
        let plan = decode(&input(&[[Token::Thick.byte(), 0, arg]])).unwrap();
        let mut bytes = 0;
        let done: Result<(), ()> = snapshots(&plan, |_, snapshot| {
            bytes = snapshot.visible_chars[0]
                .as_bytes_with(&snapshot.clusters)
                .len();
            Ok(())
        });
        done.unwrap();
        assert_eq!(bytes, 1 + 2 * marks, "{arg}");
    }
}

#[test]
fn a_linked_address_is_a_link_over_its_own_text() {
    let found = found(&[[Token::LinkedAddress.byte(), 1, 5]]);
    assert_eq!(found.targets.len(), 2);
    assert_eq!(found.targets[0].kind, HintTargetKind::Link);
    assert_eq!(found.targets[0].shown, shared::link_url(5, 0));
}

#[test]
fn draw_scroll_and_resize_end_a_step_each() {
    let plan = decode(&input(&[
        [Token::Draw.byte(), 0, 0],
        [Token::Scroll.byte(), 3, 2],
        [Token::Scroll.byte(), 3, 1],
        [Token::Resize.byte(), 0, 44],
        [b'a' - b' ', 0, 0],
    ]))
    .unwrap();
    let actions: Vec<Action> = plan.steps.iter().map(|step| step.action).collect();
    assert_eq!(
        actions,
        [
            Action::Draw,
            Action::Scroll {
                rows_back: 8,
                extra_rows: EXTRA_ROW_CHOICES[1]
            },
            Action::Scroll {
                rows_back: 0,
                extra_rows: EXTRA_ROW_CHOICES[0]
            },
            Action::Resize {
                columns: COLUMN_CHOICES[2],
                rows: ROW_CHOICES[5]
            },
            Action::Draw,
        ]
    );
}

#[test]
fn a_scroll_shows_history_and_the_extra_rows_above_it() {
    let plan = decode(&input(&[
        [Token::LineBreak.byte(), 6, 0],
        [Token::Scroll.byte(), 3, 4],
    ]))
    .unwrap();
    let mut seen = (0, 0);
    let done: Result<(), ()> = snapshots(&plan, |_, snapshot| {
        seen = (snapshot.scroll_offset, snapshot.row_offsets.len());
        Ok(())
    });
    done.unwrap();
    assert_eq!(seen, (8, 24 + EXTRA_ROW_CHOICES[2]));
}

#[test]
fn steps_and_expansion_are_capped() {
    let plan = decode(&input(&[[Token::Draw.byte(), 0, 0]; MAX_STEPS + 3])).unwrap();
    assert_eq!(plan.steps.len(), MAX_STEPS);
    for token in [b'a' - b' ', Token::Sample.byte(), Token::Thick.byte()] {
        let bytes = sent(&[[token, 12, 0]; 40]).len();
        assert!(bytes <= EXPANDED_CAP, "{token}");
        assert!(bytes > EXPANDED_CAP - 300, "{token}");
    }
}
