// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Hints mode in a whole window, drawn frame by frame.

use std::fmt::Write as _;
use std::sync::Arc;

use conv2::ConvUtil;
use egui::{Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect, TouchPhase, Vec2};
use freminal_common::buffer_states::fonts::Concealment;
use freminal_common::keybindings::KeyAction;
use freminal_terminal_emulator::{interface::TerminalEmulator, snapshot::TerminalSnapshot};

use crate::gui::live_window::{
    KeyStroke, Live, Queued, Ran, TestKey, key, sent_to_panes, text, window_id,
};
use crate::gui::panes::{PaneId, PaneIdGenerator, SplitDirection};
use crate::gui::test_support::{ShowHarness, pane_with_input_rx};
use crate::gui::toast::{ToastKind, ToastPlacement, ToastStack, click_area_layer};
use crate::gui::window_overlay::{PaneSurface, window_layer};

/// No event types, and every key as an escape code with event types.
const PROGRAMS: [&[u8]; 2] = [b"", b"\x1b[=10;1u"];

/// A program that asks for every mouse event, so that a click reaching it is
/// seen.
const MOUSE: &[u8] = b"\x1b[?1003h\x1b[?1006h";

/// Make `snapshot` what the focused pane shows.
fn publish(live: &mut Live, snapshot: TerminalSnapshot) {
    let focused = live.focused();
    live.pane_mut(focused).arc_swap.store(Arc::new(snapshot));
}

fn open_hints(live: &mut Live) {
    let focused = live.focused();
    PaneSurface::Hints.open(&mut live.pane_mut(focused).view_state);
}

/// A window showing `output`, with hints mode open and searched.
fn hinting(output: &[u8]) -> Live {
    let mut live = Live::new(1);
    live.program_prints(output);
    open_hints(&mut live);
    live.settle();
    assert!(is_open(&live), "setup: hints mode is open");
    live.keys_sent();
    live
}

fn is_open(live: &Live) -> bool {
    live.pane(live.focused()).view_state.hints.is_open()
}

fn open_in(live: &Live, pane: PaneId) -> bool {
    live.pane(pane).view_state.hints.is_open()
}

/// The keys of `word`, pressed and released, one to a frame.
fn type_word(live: &mut Live, word: &str) -> Vec<Ran> {
    word.chars()
        .map(|letter| {
            let key = TestKey::letter(letter);
            let ran = live.stroke(key, KeyStroke::Press);
            live.stroke(key, KeyStroke::Release);
            ran
        })
        .collect()
}

/// A key press with `modifiers` and the text it types, as egui reports them.
fn typed_with(key: Key, typed: &str, modifiers: Modifiers) -> Vec<Event> {
    vec![
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        },
        text(typed),
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: false,
            repeat: false,
            modifiers,
        },
    ]
}

/// The two-letter tags a frame painted, and their middles.
fn tags(ran: &Ran) -> Vec<(String, Pos2)> {
    ran.texts
        .iter()
        .filter(|(text, _)| text.len() == 2 && text.chars().all(|c| c.is_ascii_lowercase()))
        .cloned()
        .collect()
}

fn footer(ran: &Ran) -> Option<&str> {
    ran.texts
        .iter()
        .map(|(text, _)| text.as_str())
        .find(|text| text.contains("Esc leaves"))
}

/// The focused pane's cell grid and cell size.
fn grid(live: &Live) -> (Rect, Vec2) {
    let inputs = live.pane(live.focused()).render_cache.pointer_report_inputs;
    (inputs.terminal_rect, inputs.cell_size)
}

/// The cell a label with its middle at `at` starts in, give or take the width
/// of a two-letter label.
#[track_caller]
fn assert_label_at(live: &Live, at: Pos2, column: u16, row: u16) {
    let (rect, cell) = grid(live);
    let across = (at.x - rect.left()) / cell.x - f32::from(column);
    let down = (at.y - rect.top()) / cell.y - f32::from(row);
    assert!(
        (0.5..2.0).contains(&across) && (0.0..1.0).contains(&down),
        "the label is {across} cells across and {down} down from column {column}, row {row}"
    );
}

fn link(address: &str, shown: &str) -> String {
    format!("\x1b]8;;{address}\x1b\\{shown}\x1b]8;;\x1b\\")
}

// ── Where the labels are ────────────────────────────────────────

#[test]
fn a_label_is_on_the_cell_its_target_starts_in() {
    let mut live = Live::new(1);
    live.program_prints(b"\r\nabc 1234\r\n\x1b#6ab 5678\r\n");
    open_hints(&mut live);
    let ran = live.settle();
    let tags = tags(&ran);
    assert_eq!(tags.len(), 2, "{tags:?}");
    let at = |tag: &str| tags.iter().find(|(t, _)| t == tag).expect("painted").1;
    // The lower of the two has the first tag.
    assert_label_at(&live, at("as"), 4, 1);
    // A double-width row's third column is the sixth cell across.
    assert_label_at(&live, at("aa"), 6, 2);
}

#[test]
fn a_label_stays_inside_the_terminal() {
    let mut live = Live::new(1);
    live.settle();
    // A screen as wide as the pane, with a one-cell link in its last column.
    let (rect, cell) = grid(&live);
    let columns = (rect.width() / cell.x)
        .floor()
        .approx_as::<usize>()
        .expect("a column count");
    let (mut emulator, _rx) = TerminalEmulator::new_headless(None);
    emulator
        .set_win_size(columns, 12, 8, 16)
        .expect("a usable size");
    let output = format!(
        "{}{}",
        " ".repeat(columns - 1),
        link("https://a.example/", "x")
    );
    emulator.handle_incoming_data(output.as_bytes());
    publish(&mut live, emulator.build_snapshot());
    open_hints(&mut live);
    let ran = live.settle();
    let at = tags(&ran)[0].1;
    // Two letters are wider than the cell that is left.
    assert!(
        at.x + cell.x <= rect.right(),
        "{at:?} in {rect:?}, cells {cell:?}"
    );
}

#[test]
fn labels_follow_the_view_into_scrollback() {
    let mut harness = ShowHarness::new();
    let mut output = String::new();
    for line in 0..60 {
        let words = if line == 30 { "1234" } else { "word" };
        let _ = write!(output, "{words}\r\n");
    }
    harness.feed(output.as_bytes());
    // Sixty lines and the empty one after them, twelve to a screen.
    let snapshot = harness.scroll_to(25);
    let top = 61 - 12 - 25;
    let mut live = Live::new(1);
    publish(&mut live, snapshot);
    open_hints(&mut live);
    let ran = live.settle();
    let tags = tags(&ran);
    assert_eq!(tags.len(), 1, "{tags:?}");
    assert_label_at(
        &live,
        tags[0].1,
        0,
        u16::try_from(30 - top).expect("on screen"),
    );
}

#[test]
fn labels_count_a_fold_as_one_row_and_skip_what_it_hides() {
    let mut harness = ShowHarness::new();
    let snapshot = harness.feed(
        b"\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\cmd\r\n\x1b]133;C\x1b\\\
          1111\r\n2222\r\n3333\r\n4444\r\n\x1b]133;D;0\x1b\\\r\n5678\r\n",
    );
    let block = snapshot.command_blocks.first().expect("setup: a block").id;
    let mut live = Live::new(1);
    publish(&mut live, snapshot);
    open_hints(&mut live);
    let open = live.settle();
    assert_eq!(tags(&open).len(), 5, "setup: unfolded: {:?}", tags(&open));
    live.stroke(TestKey::ESCAPE, KeyStroke::Press);

    let focused = live.focused();
    live.pane_mut(focused)
        .view_state
        .folded_blocks
        .insert(block);
    open_hints(&mut live);
    let ran = live.settle();
    let tags = tags(&ran);
    assert_eq!(tags.len(), 1, "{tags:?}");
    // The command line, the placeholder, then the line after the block.
    assert_label_at(&live, tags[0].1, 0, 2);
}

#[test]
fn what_a_fold_hides_is_not_tagged() {
    let mut harness = ShowHarness::new();
    let snapshot = harness.feed(
        b"\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\cmd\r\n\x1b]133;C\x1b\\\
          1111\r\n2222\r\n3333\r\n\x1b]133;D;0\x1b\\",
    );
    let block = snapshot.command_blocks.first().expect("setup: a block").id;
    let mut live = Live::new(1);
    publish(&mut live, snapshot);
    let focused = live.focused();
    live.pane_mut(focused)
        .view_state
        .folded_blocks
        .insert(block);
    live.settle();
    open_hints(&mut live);
    let ran = live.settle();
    assert_eq!(footer(&ran), Some(NOTHING_FOUND));
    let ran = live.frame(vec![text("a"), text("a")]);
    assert_eq!(ran.copied, Vec::<String>::new());
}

#[test]
fn a_first_letter_leaves_only_its_tags_and_confirming_leaves_none() {
    // More targets than the nine that three letters tag.
    let mut output = (1000..1010)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    output.push_str("\r\n");
    output.push_str(&link("https://a.example/", "here"));
    let mut live = hinting(output.as_bytes());
    let all = live.settle();
    assert_eq!(tags(&all).len(), 11, "{:?}", tags(&all));
    assert!(footer(&all).is_some());

    type_word(&mut live, "s");
    let narrowed = live.settle();
    assert!(!tags(&narrowed).is_empty() && tags(&narrowed).len() < 11);
    assert!(tags(&narrowed).iter().all(|(t, _)| t.starts_with('s')));

    type_word(&mut live, "a");
    assert!(!is_open(&live), "setup: a tag copies and leaves");

    open_hints(&mut live);
    live.settle();
    // The link is the lowest target, so it has the first tag.
    live.frame(typed_with(Key::A, "a", Modifiers::NONE));
    live.frame(typed_with(Key::A, "a", Modifiers::SHIFT));
    let asking = live.settle();
    assert_eq!(tags(&asking), []);
    assert!(footer(&asking).is_some_and(|text| text.contains("https://a.example/")));
}

#[test]
fn a_screen_with_nothing_to_pick_keeps_the_keys() {
    let mut live = Live::new(1);
    live.program_prints(b"hello");
    open_hints(&mut live);
    let ran = live.settle();
    assert_eq!(footer(&ran), Some(NOTHING_FOUND));
    live.keys_sent();
    type_word(&mut live, "as");
    assert!(is_open(&live));
    assert_eq!(live.keys_sent(), []);
}

// ── What picking does ───────────────────────────────────────────

#[test]
fn a_tag_copies_and_shift_on_its_second_letter_asks_to_open() {
    let output = link("https://a.example/", "https://a.example/");
    let told = |live: &Live| {
        live.gui
            .toasts
            .borrow()
            .last_text()
            .map(|(title, _)| title.to_owned())
    };

    let mut live = hinting(output.as_bytes());
    live.frame(typed_with(Key::A, "a", Modifiers::NONE));
    let ran = live.frame(typed_with(Key::A, "a", Modifiers::NONE));
    assert_eq!(ran.copied, ["https://a.example/"]);
    assert_eq!(ran.opened, Vec::<String>::new());
    assert_eq!(told(&live).as_deref(), Some("Copied to clipboard"));
    assert!(!is_open(&live));
    assert_eq!(live.keys_sent(), []);

    let mut live = hinting(output.as_bytes());
    live.frame(typed_with(Key::A, "a", Modifiers::NONE));
    let ran = live.frame(typed_with(Key::A, "a", Modifiers::SHIFT));
    assert_eq!((ran.copied, ran.opened), (Vec::new(), Vec::new()));
    let ran = live.settle();
    assert!(offers_enter(&ran), "setup: the question is seen");
    let ran = live.stroke(TestKey::ENTER, KeyStroke::Press);
    assert_eq!(ran.opened, ["https://a.example/"]);
    assert_eq!(ran.copied, Vec::<String>::new());
    assert_eq!(told(&live), None);
    assert!(!is_open(&live));
    assert_eq!(live.keys_sent(), []);
}

#[test]
fn a_link_that_hides_its_address_is_opened_on_enter_alone() {
    let output = link("https://a.example/x", "here");
    for program in PROGRAMS {
        let mut live = hinting([program, output.as_bytes()].concat().as_slice());
        type_word(&mut live, "a");
        let asked = live.frame(typed_with(Key::A, "a", Modifiers::SHIFT));
        assert_eq!(asked.opened, Vec::<String>::new());
        assert!(is_open(&live));
        let ran = live.stroke(TestKey::ENTER, KeyStroke::Press);
        assert_eq!(ran.opened, ["https://a.example/x"]);
        assert!(!is_open(&live));
        for _ in 0..4 {
            live.stroke(TestKey::ENTER, KeyStroke::Repeat);
        }
        live.stroke(TestKey::ENTER, KeyStroke::Release);
        assert_eq!(live.keys_sent(), [], "{program:?}");

        let mut live = hinting([program, output.as_bytes()].concat().as_slice());
        type_word(&mut live, "a");
        live.frame(typed_with(Key::A, "a", Modifiers::SHIFT));
        let ran = live.stroke(TestKey::ESCAPE, KeyStroke::Press);
        assert_eq!((ran.opened, ran.copied), (Vec::new(), Vec::new()));
        assert!(!is_open(&live));
    }
}

#[test]
fn text_carried_over_from_an_earlier_frame_picks_a_tag() {
    let mut live = hinting(b"1234");
    let ran = live.frame(vec![text("a"), text("a")]);
    assert_eq!(ran.copied, ["1234"]);
}

#[test]
fn what_has_just_gone_is_not_picked_by_a_key_of_the_same_frame() {
    let mut harness = ShowHarness::new();
    let mut live = Live::new(1);
    publish(&mut live, harness.feed(b"1234\r\n5678"));
    open_hints(&mut live);
    live.settle();
    // The line of `5678`, which has the first tag, is replaced.
    publish(&mut live, harness.feed(b"\rzzzz"));
    let ran = live.frame(vec![text("a"), text("a")]);
    assert_eq!(ran.copied, Vec::<String>::new());
    assert!(is_open(&live), "the other target is still there");
}

// ── What reaches the programs ───────────────────────────────────

/// Two panes side by side, the focused one showing a number, with every key
/// broadcast to both.
fn broadcasting(program: &[u8]) -> Live {
    let mut live = Live::split();
    live.program_prints([program, b"1234"].concat().as_slice());
    live.win.tabs.active_tab_mut().broadcast_input = true;
    live.settle();
    live.stroke(TestKey::letter('q'), KeyStroke::Press);
    live.stroke(TestKey::letter('q'), KeyStroke::Release);
    let reached = live.keys_sent().len();
    assert!(reached >= 2, "setup: both panes are sent keys: {reached}");
    live
}

#[test]
fn no_key_reaches_any_pane_while_the_mode_takes_it() {
    for program in PROGRAMS {
        let mut live = broadcasting(program);
        let a = TestKey::letter('a');
        // Typed in the frame that opens the mode.
        open_hints(&mut live);
        live.stroke(TestKey::letter('z'), KeyStroke::Press);
        for _ in 0..3 {
            live.stroke(TestKey::letter('z'), KeyStroke::Repeat);
        }
        live.stroke(TestKey::letter('z'), KeyStroke::Release);
        live.queue_keypad_enter(KeyStroke::Press);
        live.frame(Vec::new());
        assert!(is_open(&live), "setup: {program:?}");
        // Held: the repeat of a tag's first letter is not its second.
        live.stroke(a, KeyStroke::Press);
        for _ in 0..3 {
            let ran = live.stroke(a, KeyStroke::Repeat);
            assert_eq!(ran.copied, Vec::<String>::new());
        }
        live.stroke(a, KeyStroke::Release);
        // The frame that closes it, and the key held past that.
        let ran = live.stroke(a, KeyStroke::Press);
        assert_eq!(ran.copied, ["1234"], "{program:?}");
        assert!(!is_open(&live));
        for _ in 0..3 {
            live.stroke(a, KeyStroke::Repeat);
        }
        live.stroke(a, KeyStroke::Release);
        assert_eq!(live.keys_sent(), [], "{program:?}");

        live.stroke(TestKey::letter('q'), KeyStroke::Press);
        assert!(
            live.keys_sent().len() >= 2,
            "a key arrives once the mode is closed: {program:?}"
        );
    }
}

#[test]
fn the_frames_keys_are_not_left_for_anything_drawn_later() {
    let mut live = hinting(b"1234");
    let mut events = typed_with(Key::Tab, "x", Modifiers::NONE);
    events.extend([
        Event::Paste("p".to_owned()),
        Event::Copy,
        Event::Cut,
        key(Key::Enter, true),
    ]);
    live.frame(events);
    let left = live.ctx.input(|input| input.events.clone());
    assert_eq!(left, [], "setup: the frame had keys");
}

#[test]
fn tab_and_the_arrows_do_not_move_the_focus_off_the_terminal() {
    for search_bar_too in [false, true] {
        let mut live = Live::new(2);
        live.program_prints(b"1234");
        live.queued = Queued::Recorded;
        if search_bar_too {
            let focused = live.focused();
            PaneSurface::SearchBar.open(&mut live.pane_mut(focused).view_state);
            live.settle();
        }
        open_hints(&mut live);
        live.settle();
        let focused = live.ctx.memory(egui::Memory::focused);
        assert!(focused.is_some(), "setup: {search_bar_too}");
        for pressed in [Key::Tab, Key::ArrowUp, Key::ArrowRight, Key::Tab] {
            live.frame(vec![key(pressed, true), key(pressed, false)]);
            live.settle();
            let now = live.ctx.memory(egui::Memory::focused);
            assert_eq!(now, focused, "{pressed:?}, search bar {search_bar_too}");
        }
        assert!(is_open(&live));
    }
}

#[test]
fn nothing_of_the_panes_is_offered_as_clickable() {
    let mut live = Live::new(1);
    live.program_prints(link("https://a.example/", "a link to hover").as_bytes());
    let over = egui::pos2(40.0, 50.0);
    live.frame(vec![Event::PointerMoved(over)]);
    let ran = live.settle();
    assert_eq!(ran.cursor, egui::CursorIcon::PointingHand, "setup: a link");
    open_hints(&mut live);
    let ran = live.settle();
    assert_eq!(ran.cursor, egui::CursorIcon::Default);
}

#[test]
fn pointer_motion_is_held_back_between_frames() {
    let mut live = hinting(b"1234");
    let suppressed = |live: &Live| {
        live.pane(live.focused())
            .render_cache
            .pointer_report_inputs
            .any_suppressor()
    };
    assert!(suppressed(&live));
    live.stroke(TestKey::ESCAPE, KeyStroke::Press);
    live.settle();
    assert!(!suppressed(&live));
}

#[test]
fn a_press_on_the_scrollbar_leaves_without_scrolling() {
    let mut harness = ShowHarness::new();
    harness.feed("line\r\n".repeat(60).as_bytes());
    let mut live = Live::new(1);
    publish(&mut live, harness.scroll_to(25));
    let focused = live.focused();
    live.pane_mut(focused).view_state.scroll_offset = 25;
    live.settle();
    let (rect, _) = grid(&live);
    let top_of_track = egui::pos2(rect.right() - 4.0, rect.top() + 4.0);
    open_hints(&mut live);
    live.settle();
    live.frame(vec![Event::PointerMoved(top_of_track)]);
    live.frame(vec![press(
        top_of_track,
        PointerButton::Primary,
        true,
        Modifiers::NONE,
    )]);
    assert!(!is_open(&live));
    live.settle();
    assert_eq!(live.pane(focused).view_state.scroll_offset, 25);
    live.frame(vec![press(
        top_of_track,
        PointerButton::Primary,
        false,
        Modifiers::NONE,
    )]);
    live.settle();
    live.frame(vec![press(
        top_of_track,
        PointerButton::Primary,
        true,
        Modifiers::NONE,
    )]);
    assert_ne!(
        live.pane(focused).view_state.scroll_offset,
        25,
        "setup: the next press is on the scrollbar"
    );
}

// ── Answering the question ──────────────────────────────────────

#[test]
fn an_enter_in_the_frame_that_asks_does_not_open() {
    let address = "https://a.example/x";
    for output in [
        link(address, "here"),
        link(address, address),
        address.to_owned(),
    ] {
        let mut live = hinting(output.as_bytes());
        let mut events = typed_with(Key::A, "a", Modifiers::NONE);
        events.extend(typed_with(Key::A, "a", Modifiers::SHIFT));
        events.extend([key(Key::Enter, true), key(Key::Enter, false)]);
        let ran = live.frame(events);
        assert_eq!(ran.opened, Vec::<String>::new(), "{output:?}");
        assert!(is_open(&live), "{output:?}");
        assert!(
            footer(&ran).is_some_and(|text| text.contains(address)),
            "setup: the frame asks"
        );
        let ran = live.stroke(TestKey::ENTER, KeyStroke::Press);
        assert_eq!(ran.opened, [address], "{output:?}");
    }
}

/// A window of two panes, the focused one above the other.
fn stacked() -> Live {
    let mut live = Live::new(1);
    let id = PaneIdGenerator::new(100).next_id();
    let (pane, rx) = pane_with_input_rx(id, TerminalSnapshot::empty());
    let tab = live.win.tabs.active_tab_mut();
    tab.pane_tree
        .split_with_id(tab.active_pane, SplitDirection::Vertical, pane)
        .expect("the split succeeds");
    live.panes.push((id, rx));
    live.settle();
    live
}

/// Make the focused pane, which is above another, `by` more of the height.
fn resize(live: &mut Live, by: f32) {
    let focused = live.focused();
    live.win
        .tabs
        .active_tab_mut()
        .pane_tree
        .resize_split(focused, SplitDirection::Vertical, by)
        .expect("a split to resize");
    live.settle();
}

#[test]
fn a_pane_too_small_for_the_question_does_not_offer_enter() {
    let mut live = stacked();
    resize(&mut live, -1.0);
    let address = format!("https://a.example/{}", "b".repeat(450));
    live.program_prints(link(&address, "here").as_bytes());
    open_hints(&mut live);
    live.settle();
    type_word(&mut live, "a");
    live.frame(typed_with(Key::A, "a", Modifiers::SHIFT));

    // Small, then grown, then shrunk, then grown again.
    for (by, fits) in [(0.0, false), (1.0, true), (-1.0, false), (1.0, true)] {
        resize(&mut live, by);
        let ran = live.settle();
        let said = footer(&ran).expect("a footer").to_owned();
        assert_eq!(said.contains(&address), fits, "{by}: {said}");
        assert_eq!(said.contains("too small"), !fits, "{by}: {said}");
        if fits {
            continue;
        }
        let ran = live.stroke(TestKey::ENTER, KeyStroke::Press);
        live.stroke(TestKey::ENTER, KeyStroke::Release);
        assert_eq!(ran.opened, Vec::<String>::new(), "{by}");
        assert!(is_open(&live), "{by}");
    }
    let ran = live.stroke(TestKey::ENTER, KeyStroke::Press);
    assert_eq!(ran.opened, [address]);
}

// ── A question something covers ─────────────────────────────────

/// A window asking about a link whose address takes the pane's whole width,
/// with the footer at the top, away from the targets.
fn asking_at_the_top(mut live: Live, search_bar: bool) -> (Live, String) {
    let (mut emulator, rows) = filling(&mut live);
    let address = format!("https://a.example/{}", "b".repeat(450));
    let targets = format!("1234 5678 {}", link(&address, "here"));
    write_row(&mut live, &mut emulator, rows, &targets);
    if search_bar {
        let focused = live.focused();
        PaneSurface::SearchBar.open(&mut live.pane_mut(focused).view_state);
        live.settle();
    }
    open_hints(&mut live);
    live.settle();
    type_word(&mut live, "a");
    live.frame(typed_with(Key::A, "a", Modifiers::SHIFT));
    (live, address)
}

/// The middle of the question.
fn question(ran: &Ran) -> Pos2 {
    ran.texts
        .iter()
        .find(|(text, _)| text.starts_with("Open this address?"))
        .expect("a question")
        .1
}

/// Push `count` toasts onto the stack at the top right, which grows down.
fn raise_toasts(live: &Live, count: usize) {
    for n in 0..count {
        live.gui.toasts.borrow_mut().push_positioned(
            ToastKind::Info,
            format!("toast {n}"),
            None,
            ToastPlacement::TOP_RIGHT,
        );
    }
}

/// Whether a toast is over the question whose middle is `at`: it is as wide as
/// the pane and several lines tall.
fn a_toast_is_over(live: &Live, at: Pos2) -> bool {
    let visible = live.ctx.memory(|memory| memory.areas().visible_layer_ids());
    (0..64).map(click_area_layer).any(|layer| {
        visible.contains(&layer)
            && live
                .ctx
                .memory(|memory| memory.area_rect(layer.id))
                .is_some_and(|area| {
                    area.y_range()
                        .intersects((at.y - 20.0..=at.y + 20.0).into())
                })
    })
}

#[test]
fn a_covered_question_moves_and_can_be_answered() {
    let (mut live, address) = asking_at_the_top(Live::new(1), false);
    let before = question(&live.settle());
    raise_toasts(&live, 5);
    live.settle();
    let ran = live.settle();
    assert!(a_toast_is_over(&live, before), "setup: {before:?}");
    let after = question(&ran);
    assert!(after.y > before.y + 100.0, "{before:?} {after:?}");
    assert!(!a_toast_is_over(&live, after), "setup: {after:?}");
    let ran = live.stroke(TestKey::ENTER, KeyStroke::Press);
    assert_eq!(ran.opened, [address]);
}

#[test]
fn a_toast_raised_since_the_question_was_drawn_holds_enter() {
    let (mut live, _) = asking_at_the_top(Live::new(1), false);
    let at = question(&live.settle());
    raise_toasts(&live, 5);
    // The one frame that draws the toast, over the question.
    let ran = live.frame(Vec::new());
    assert_eq!(question(&ran), at, "setup: it has not moved yet");
    assert!(a_toast_is_over(&live, at), "setup");
    let ran = live.stroke(TestKey::ENTER, KeyStroke::Press);
    assert_eq!(ran.opened, Vec::<String>::new());
    assert!(is_open(&live));
    // The frame that refuses already shows the question out from under it.
    let moved = question(&ran);
    assert!(moved.y > at.y + 100.0, "{at:?} {moved:?}");
}

#[test]
fn a_toast_over_both_sides_is_said_by_the_frame_that_refuses_enter() {
    let (mut live, _) = asking_at_the_top(short(), false);
    live.settle();
    raise_toasts(&live, 5);
    let ran = live.frame(Vec::new());
    assert!(offers_enter(&ran), "setup: it was not known yet");
    let ran = live.stroke(TestKey::ENTER, KeyStroke::Press);
    assert_eq!(ran.opened, Vec::<String>::new());
    assert_eq!(footer(&ran), Some(COVERED));
}

#[test]
fn the_panes_own_search_bar_covers_the_question() {
    let (mut live, address) = asking_at_the_top(Live::new(1), true);
    let ran = live.settle();
    let pane = live.focused();
    let bar = live
        .ctx
        .memory(|memory| memory.area_rect(PaneSurface::SearchBar.area_id(pane)))
        .expect("the search bar is drawn");
    let at = question(&ran);
    let (rect, _) = grid(&live);
    assert!(
        bar.center().y < rect.center().y,
        "setup: the bar is at the top"
    );
    assert!(
        at.y > rect.center().y,
        "moved from under the bar: {at:?}, {bar:?}"
    );
    let ran = live.stroke(TestKey::ENTER, KeyStroke::Press);
    assert_eq!(ran.opened, [address]);
}

/// A pane short enough for the stack of toasts to reach down both its sides.
fn short() -> Live {
    let mut live = stacked();
    resize(&mut live, -0.2);
    live
}

const NOTHING_FOUND: &str = "Nothing to pick was found. Esc leaves.";
const NOTHING_LEFT: &str = "Nothing is left to pick. Esc leaves.";
const COVERED: &str = "Something covers the address, so it will not be opened. Esc leaves.";

/// Whether the frame's footer offers Enter.
fn offers_enter(ran: &Ran) -> bool {
    footer(ran).is_some_and(|text| text.contains("Enter opens it."))
}

/// Press Enter after `last`, the last drawn frame, and check that it opened
/// exactly if that frame offered it.
#[track_caller]
fn assert_enter_is_as_offered(live: &mut Live, last: &Ran, offered: bool, state: &str) {
    assert_eq!(offers_enter(last), offered, "{state}: {:?}", footer(last));
    let ran = live.stroke(TestKey::ENTER, KeyStroke::Press);
    live.stroke(TestKey::ENTER, KeyStroke::Release);
    assert_eq!(!ran.opened.is_empty(), offered, "{state}");
    assert_eq!(is_open(live), !offered, "{state}");
}

/// Open the mode and ask about the link again, after an Enter that opened it.
fn ask_again(live: &mut Live) -> Ran {
    open_hints(live);
    live.settle();
    type_word(live, "a");
    live.frame(typed_with(Key::A, "a", Modifiers::SHIFT));
    live.settle()
}

#[test]
fn in_every_state_of_the_question_enter_is_offered_exactly_when_it_works() {
    let mut live = short();
    let (mut emulator, rows) = filling(&mut live);
    let address = format!("https://a.example/{}", "b".repeat(450));
    let targets = format!("1234 5678 {}", link(&address, "here"));
    write_row(&mut live, &mut emulator, rows, &targets);

    // Asked and answered in the same frame: no question has been drawn.
    open_hints(&mut live);
    let last = live.settle();
    assert!(!offers_enter(&last), "never drawn");
    let mut events = typed_with(Key::A, "a", Modifiers::NONE);
    events.extend(typed_with(Key::A, "a", Modifiers::SHIFT));
    events.extend([key(Key::Enter, true), key(Key::Enter, false)]);
    let ran = live.frame(events);
    assert_eq!(ran.opened, Vec::<String>::new(), "never drawn");

    let last = live.settle();
    let top = question(&last);
    live.gui.about_window_open = true;
    let last = live.settle();
    assert_enter_is_as_offered(&mut live, &last, false, "a dialog has the keyboard");
    live.gui.about_window_open = false;

    let last = live.settle();
    assert_enter_is_as_offered(&mut live, &last, true, "in full");

    ask_again(&mut live);
    resize(&mut live, -0.2);
    let last = live.settle();
    assert!(footer(&last).is_some_and(|text| text.contains("too small")));
    assert_enter_is_as_offered(&mut live, &last, false, "too small");
    resize(&mut live, 0.2);

    // One toast is over the top alone.
    live.settle();
    raise_toasts(&live, 1);
    live.settle();
    let last = live.settle();
    assert!(a_toast_is_over(&live, top), "setup: {top:?}");
    assert!(question(&last).y > top.y + 50.0, "setup: moved");
    assert_enter_is_as_offered(&mut live, &last, true, "covered on one side");

    ask_again(&mut live);
    raise_toasts(&live, 4);
    live.settle();
    let last = live.settle();
    assert_eq!(footer(&last), Some(COVERED));
    assert_enter_is_as_offered(&mut live, &last, false, "covered on both sides");

    *live.gui.toasts.borrow_mut() = ToastStack::default();
    let last = live.frame(Vec::new());
    assert_eq!(
        footer(&last),
        Some(COVERED),
        "setup: not yet known to be clear"
    );
    let last = live.settle();
    assert_enter_is_as_offered(&mut live, &last, true, "clear again");
}

#[test]
fn the_clear_side_is_judged_by_where_the_question_would_be() {
    // Three toasts reach the question at the bottom of this pane, but stop
    // well above where the shorter notice would be there.
    let mut live = stacked();
    resize(&mut live, -0.16);
    let (mut live, _) = asking_at_the_top(live, false);
    live.settle();
    raise_toasts(&live, 3);
    live.settle();
    let last = live.settle();
    let (rect, _) = grid(&live);
    let toasts_end = (0..3)
        .filter_map(|n| {
            live.ctx
                .memory(|memory| memory.area_rect(click_area_layer(n).id))
        })
        .map(|area| area.bottom())
        .fold(rect.top(), f32::max);
    assert!(
        toasts_end < rect.bottom() - 60.0,
        "setup: {toasts_end} {rect:?}"
    );
    assert_eq!(footer(&last), Some(COVERED));
}

#[test]
fn a_question_covered_on_both_sides_is_not_answered_until_it_is_clear() {
    let (mut live, address) = asking_at_the_top(short(), false);
    let top = question(&live.settle());
    let (rect, _) = grid(&live);
    let bottom = egui::pos2(top.x, rect.bottom() - (top.y - rect.top()));
    assert!(
        bottom.y > top.y + 50.0,
        "setup: two sides: {top:?} {bottom:?}"
    );
    raise_toasts(&live, 5);
    live.settle();
    let ran = live.settle();
    assert!(a_toast_is_over(&live, top), "setup: {top:?}");
    assert!(a_toast_is_over(&live, bottom), "setup: {bottom:?}");
    assert_eq!(footer(&ran), Some(COVERED));
    let ran = live.stroke(TestKey::ENTER, KeyStroke::Press);
    live.stroke(TestKey::ENTER, KeyStroke::Release);
    assert_eq!(ran.opened, Vec::<String>::new());
    assert!(is_open(&live));

    *live.gui.toasts.borrow_mut() = ToastStack::default();
    // The frame that takes the toasts off the screen still counts them, and
    // asks for another, as nothing else may.
    let ran = live.frame(Vec::new());
    assert_eq!(footer(&ran), Some(COVERED), "setup");
    let ran = live.frame(Vec::new());
    assert!(
        live.ctx
            .repaint_causes()
            .iter()
            .any(|cause| cause.file.ends_with("surface.rs") && cause.file.contains("hints")),
        "{:?}",
        live.ctx.repaint_causes()
    );
    assert_eq!(question(&ran), top);
    let ran = live.stroke(TestKey::ENTER, KeyStroke::Press);
    assert_eq!(ran.opened, [address]);
}

// ── Where the footer is ─────────────────────────────────────────

/// An emulator whose screen fills the focused pane, and its number of rows.
fn filling(live: &mut Live) -> (TerminalEmulator, usize) {
    live.settle();
    let (rect, cell) = grid(live);
    let cells = |across: f32| across.floor().approx_as::<usize>().expect("a count");
    let rows = cells(rect.height() / cell.y);
    let (mut emulator, _rx) = TerminalEmulator::new_headless(None);
    emulator
        .set_win_size(cells(rect.width() / cell.x), rows, 8, 16)
        .expect("a usable size");
    (emulator, rows)
}

/// Write `words` at the start of `row`, counted from one, and show it.
fn write_row(live: &mut Live, emulator: &mut TerminalEmulator, row: usize, words: &str) {
    emulator.handle_incoming_data(format!("\x1b[{row};1H\x1b[2K{words}").as_bytes());
    publish(live, emulator.build_snapshot());
}

/// Whether the footer is painted in the upper half of the terminal.
fn footer_is_above(live: &Live, ran: &Ran) -> bool {
    let (rect, _) = grid(live);
    let (_, at) = ran
        .texts
        .iter()
        .find(|(text, _)| text.contains("Esc leaves"))
        .expect("a footer");
    at.y < rect.center().y
}

#[test]
fn the_footer_is_where_it_covers_fewer_targets_and_else_at_the_bottom() {
    // Targets in the first and in the last row.
    for (first, last, above) in [
        ("", "1234 5678", true),
        ("1234 5678", "", false),
        ("1234", "5678", false),
        ("1234", "5678 9012", true),
        ("1234 5678", "9012", false),
    ] {
        let mut live = Live::new(1);
        let (mut emulator, rows) = filling(&mut live);
        write_row(&mut live, &mut emulator, 1, first);
        write_row(&mut live, &mut emulator, rows, last);
        open_hints(&mut live);
        let ran = live.settle();
        let words = first.split_whitespace().count() + last.split_whitespace().count();
        assert_eq!(tags(&ran).len(), words, "setup: all are tagged");
        assert_eq!(footer_is_above(&live, &ran), above, "{first:?}, {last:?}");
    }
}

#[test]
fn the_footer_keeps_its_side_until_the_mode_closes() {
    let mut live = Live::new(1);
    let (mut emulator, rows) = filling(&mut live);
    write_row(&mut live, &mut emulator, 1, "1234");
    write_row(&mut live, &mut emulator, rows, "5678 9012");
    open_hints(&mut live);
    let ran = live.settle();
    assert!(footer_is_above(&live, &ran), "setup");

    type_word(&mut live, "a");
    let ran = live.settle();
    assert!(footer(&ran).is_some_and(|text| text.contains("First letter")));
    assert!(footer_is_above(&live, &ran), "a letter is typed");

    // Only the target at the top is left, which the footer now covers.
    write_row(&mut live, &mut emulator, rows, "zzzz");
    let ran = live.settle();
    assert!(is_open(&live), "setup: a target is left");
    assert!(tags(&ran).len() < 2, "setup: the others have gone");
    assert!(footer_is_above(&live, &ran), "the screen has changed");

    live.stroke(TestKey::ESCAPE, KeyStroke::Press);
    open_hints(&mut live);
    let ran = live.settle();
    assert!(!footer_is_above(&live, &ran), "chosen again");
}

// ── Text that misleads about where a link goes ──────────────────

/// How the program's link is made.
#[derive(Debug, Clone, Copy)]
enum Linked {
    /// Plain text that is detected as a URL.
    Detected,
    /// Declared with OSC 8, its address also its text.
    Declared,
}

/// `text` on screen, linked to `address`.
fn linked(how: Linked, address: &str, text: &str) -> String {
    match how {
        Linked::Detected => text.to_owned(),
        Linked::Declared => link(address, text),
    }
}

/// Ask to open the only tag of `live`, which is in hints mode. Nothing is
/// opened by the tag, the question shows `shown`, and Escape opens nothing.
#[track_caller]
fn assert_asked_and_left(live: &mut Live, shown: &str, context: &str) {
    let ran = live.settle();
    assert_eq!(tags(&ran).len(), 1, "setup, {context}: {:?}", tags(&ran));
    let first = live.frame(typed_with(Key::A, "a", Modifiers::NONE));
    let second = live.frame(typed_with(Key::A, "a", Modifiers::SHIFT));
    let ran = live.settle();
    for opened in [&first.opened, &second.opened, &ran.opened] {
        assert_eq!(opened, &Vec::<String>::new(), "{context}");
    }
    assert!(offers_enter(&ran), "{context}: {:?}", footer(&ran));
    let said = footer(&ran).expect("a footer");
    assert!(said.contains(&format!("\n{shown}\n")), "{context}: {said}");
    let ran = live.stroke(TestKey::ESCAPE, KeyStroke::Press);
    assert_eq!(
        (ran.opened, ran.copied),
        (Vec::new(), Vec::new()),
        "{context}"
    );
    assert!(!is_open(live), "{context}");
}

/// Whether the text `hidden`, in the snapshot the focused pane shows, is
/// concealed, and whether it has the colour of its background.
fn hidden_how(live: &Live, hidden: char) -> (bool, bool) {
    let snapshot = live.pane(live.focused()).arc_swap.load();
    let at = snapshot
        .visible_chars
        .iter()
        .position(|c| c.as_bytes_with(&snapshot.clusters) == hidden.to_string().as_bytes())
        .expect("the text is on the screen");
    let tag = snapshot
        .visible_tags
        .iter()
        .find(|tag| tag.start <= at && at < tag.end)
        .expect("a tag over it");
    (
        tag.attributes.concealment() == Concealment::Concealed,
        tag.colors.color == tag.colors.background_color,
    )
}

const BOTH: [Linked; 2] = [Linked::Detected, Linked::Declared];

#[test]
fn a_host_hidden_after_what_looks_like_one_is_shown() {
    let address = "https://bank.example@evil.example/";
    for (sgr, hidden) in [
        ("\x1b[8m", (true, false)),
        ("\x1b[38;2;9;9;9;48;2;9;9;9m", (false, true)),
    ] {
        for how in BOTH {
            let context = format!("{sgr:?}, {how:?}");
            let text = format!("https://bank.example{sgr}@evil.example/\x1b[0m");
            let mut live = hinting(linked(how, address, &text).as_bytes());
            assert_eq!(hidden_how(&live, '@'), hidden, "setup, {context}");
            assert_eq!(hidden_how(&live, 'b'), (false, false), "setup, {context}");
            assert_asked_and_left(&mut live, address, &context);
        }
    }
}

#[test]
fn a_letter_that_only_looks_latin_is_shown_encoded() {
    let address = "https://p\u{430}ypal.example/";
    for how in BOTH {
        let mut live = hinting(linked(how, address, address).as_bytes());
        assert_asked_and_left(
            &mut live,
            "https://p%D0%B0ypal.example/",
            &format!("{how:?}"),
        );
    }
}

#[test]
fn an_ordinary_link_is_shown_and_waits_for_enter() {
    let address = "https://example.com/a";
    for how in BOTH {
        let output = linked(how, address, address);
        let mut live = hinting(output.as_bytes());
        assert_asked_and_left(&mut live, address, &format!("{how:?}"));
        let mut live = hinting(output.as_bytes());
        type_word(&mut live, "a");
        live.frame(typed_with(Key::A, "a", Modifiers::SHIFT));
        live.settle();
        let ran = live.stroke(TestKey::ENTER, KeyStroke::Press);
        assert_eq!(ran.opened, [address], "{how:?}");
    }
}

/// A link over two rows of an emulator `columns` wide: the first ends where
/// what looks like the whole address does, and the second holds the rest and
/// `after`.
fn wrapped(how: Linked, columns: usize, between: &str, after: &str) -> (String, String) {
    let head = "https://bank.example";
    let tail = "@evil.example/";
    let address = format!("{head}{tail}");
    let pad = " ".repeat(columns - head.len());
    let (first, rest) = tail.split_at(1);
    let text = format!("{head}{first}{between}{rest}");
    (
        format!("{pad}{}{after}", linked(how, &address, &text)),
        address,
    )
}

#[test]
fn a_host_on_a_row_that_is_folded_away_is_shown() {
    for how in BOTH {
        let context = format!("{how:?}");
        let mut live = Live::new(1);
        let (mut emulator, _) = filling(&mut live);
        let columns = emulator.build_snapshot().term_width;
        // The command's output is said to start once the line has wrapped, so
        // folding it away hides the second row alone.
        let (output, address) = wrapped(how, columns, "\x1b]133;C\x1b\\", " 4242\r\n");
        emulator.handle_incoming_data(
            format!("\x1b]133;A\x1b\\\x1b]133;B\x1b\\{output}\x1b]133;D;0\x1b\\").as_bytes(),
        );
        let snapshot = emulator.build_snapshot();
        let block = snapshot.command_blocks.first().expect("setup: a block").id;
        publish(&mut live, snapshot);
        open_hints(&mut live);
        let ran = live.settle();
        assert_eq!(tags(&ran).len(), 2, "setup, unfolded: {context}");
        live.stroke(TestKey::ESCAPE, KeyStroke::Press);
        live.stroke(TestKey::ESCAPE, KeyStroke::Release);

        let focused = live.focused();
        live.pane_mut(focused)
            .view_state
            .folded_blocks
            .insert(block);
        open_hints(&mut live);
        // The number on the second row has no tag: the row is not shown.
        assert_asked_and_left(&mut live, &address, &context);
    }
}

#[test]
fn a_host_on_a_row_under_the_footer_is_shown() {
    for how in BOTH {
        let context = format!("{how:?}");
        let mut live = Live::new(1);
        let (mut emulator, rows) = filling(&mut live);
        let columns = emulator.build_snapshot().term_width;
        let (output, address) = wrapped(how, columns, "", "");
        // A target in the first row, so that the top is no better a place
        // for the footer.
        emulator.handle_incoming_data(format!("4242\x1b[{};1H{output}", rows - 1).as_bytes());
        publish(&mut live, emulator.build_snapshot());
        open_hints(&mut live);
        let ran = live.settle();
        assert_eq!(tags(&ran).len(), 2, "setup, {context}");
        let (rect, cell) = grid(&live);
        let (_, at) = ran
            .texts
            .iter()
            .find(|(text, _)| text.contains("Esc leaves"))
            .expect("a footer");
        let last_row = (rows - 1).approx_as::<f32>().expect("a row");
        assert!(
            (at.y - rect.top()) / cell.y > last_row,
            "setup, {context}: the footer is over the last row: {at:?}"
        );
        // The link has the first tag, being lower than the number.
        let first = live.frame(typed_with(Key::A, "a", Modifiers::NONE));
        let second = live.frame(typed_with(Key::A, "a", Modifiers::SHIFT));
        let ran = live.settle();
        assert_eq!(
            [first.opened, second.opened, ran.opened.clone()],
            [const { Vec::<String>::new() }; 3],
            "{context}"
        );
        let said = footer(&ran).expect("a footer");
        assert!(
            said.contains(&format!("\n{address}\n")),
            "{context}: {said}"
        );
        let ran = live.stroke(TestKey::ESCAPE, KeyStroke::Press);
        assert_eq!(ran.opened, Vec::<String>::new(), "{context}");
        assert!(!is_open(&live), "{context}");
    }
}

// ── Leaving ─────────────────────────────────────────────────────

fn press(pos: Pos2, button: PointerButton, pressed: bool, modifiers: Modifiers) -> Event {
    Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers,
    }
}

fn wheel() -> Event {
    Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        delta: egui::vec2(0.0, 3.0),
        modifiers: Modifiers::NONE,
        phase: TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
    }
}

#[test]
fn a_press_of_any_button_leaves_and_does_nothing_else() {
    let at = egui::pos2(30.0, 50.0);
    for (program, button) in [MOUSE, b""].into_iter().flat_map(|program| {
        [
            PointerButton::Primary,
            PointerButton::Secondary,
            PointerButton::Middle,
        ]
        .map(|button| (program, button))
    }) {
        let mut live = hinting(&[program, b"one two three 1234"].concat());
        sent_to_panes(&live);
        live.frame(vec![Event::PointerMoved(at)]);
        sent_to_panes(&live);
        live.frame(vec![press(at, button, true, Modifiers::NONE)]);
        assert!(!is_open(&live), "{button:?}");
        // Held and dragged over several frames, then released.
        for step in [60.0, 120.0, 180.0, 0.0] {
            live.frame(vec![Event::PointerMoved(at + egui::vec2(step, 0.0))]);
            // Motion between frames is reported from what a frame publishes.
            let published = live.pane(live.focused()).render_cache.pointer_report_inputs;
            assert!(published.any_suppressor(), "{button:?} held at {step}");
        }
        live.frame(vec![press(at, button, false, Modifiers::NONE)]);
        assert_eq!(sent_to_panes(&live), b"", "{button:?}");
        let pane = live.pane(live.focused());
        assert!(pane.view_state.context_menu_pos.is_none(), "{button:?}");
        assert!(!pane.view_state.selection.has_selection(), "{button:?}");

        if program != MOUSE {
            continue;
        }
        live.settle();
        live.frame(vec![press(at, button, true, Modifiers::NONE)]);
        live.frame(vec![press(at, button, false, Modifiers::NONE)]);
        assert_ne!(sent_to_panes(&live), b"", "the next one is the program's");
    }
}

#[test]
fn a_press_and_release_in_one_frame_leaves_and_reaches_nothing() {
    let at = egui::pos2(300.0, 300.0);
    let mut live = hinting(&[MOUSE, b"1234"].concat());
    live.frame(vec![Event::PointerMoved(at)]);
    sent_to_panes(&live);
    live.frame(vec![
        press(at, PointerButton::Primary, true, Modifiers::NONE),
        press(at, PointerButton::Primary, false, Modifiers::NONE),
    ]);
    assert!(!is_open(&live));
    live.settle();
    assert_eq!(sent_to_panes(&live), b"");
}

#[test]
fn a_turn_of_the_wheel_leaves_and_does_nothing_else() {
    let at = egui::pos2(300.0, 300.0);
    let mut live = hinting(&[MOUSE, b"1234"].concat());
    live.frame(vec![Event::PointerMoved(at)]);
    sent_to_panes(&live);
    live.frame(vec![wheel()]);
    assert!(!is_open(&live));
    assert_eq!(sent_to_panes(&live), b"");
    // The key typed in the next frame is not held back.
    live.stroke(TestKey::letter('q'), KeyStroke::Press);
    assert_eq!(sent_to_panes(&live), b"q");
    live.frame(vec![wheel()]);
    assert_ne!(sent_to_panes(&live), b"", "the next turn is the program's");
}

#[test]
fn a_press_off_the_pane_or_on_a_dialog_over_it_does_not_leave() {
    let mut live = hinting(b"1234");
    // The bars above the terminal.
    let (rect, _) = grid(&live);
    live.click(egui::pos2(rect.right() - 5.0, rect.top() - 5.0));
    assert!(is_open(&live), "off the pane");

    live.gui.about_window_open = true;
    live.settle();
    let about = live.ctx.memory(|memory| {
        memory
            .area_rect(window_layer("About Freminal").id)
            .expect("the dialog is drawn")
    });
    assert!(rect.contains(about.center()), "setup: it is over the pane");
    live.click(about.center_top() + egui::vec2(0.0, 8.0));
    assert!(is_open(&live), "on a dialog over the pane");
}

#[test]
fn a_press_on_a_toast_over_the_pane_does_not_leave() {
    let mut live = hinting(b"1234");
    let focused = live.focused();
    live.gui.toasts.borrow_mut().push_positioned(
        ToastKind::Info,
        "over the pane",
        None,
        ToastPlacement::pane_centered(window_id(), focused),
    );
    live.settle();
    let toast = live
        .ctx
        .memory(|memory| memory.area_rect(click_area_layer(0).id))
        .expect("the toast takes clicks");
    let (rect, _) = grid(&live);
    assert!(rect.contains(toast.center()), "setup: it is over the pane");
    live.frame(vec![Event::PointerMoved(toast.center())]);
    live.frame(vec![press(
        toast.center(),
        PointerButton::Primary,
        true,
        Modifiers::NONE,
    )]);
    assert!(is_open(&live));
}

#[test]
fn a_pane_that_loses_the_focus_leaves() {
    let mut live = Live::split();
    live.program_prints(b"1234");
    open_hints(&mut live);
    live.settle();
    let hinted = live.focused();
    assert!(open_in(&live, hinted), "setup");
    let other = live
        .win
        .tabs
        .active_tab()
        .pane_tree
        .iter_panes()
        .expect("the tree has panes")
        .iter()
        .map(|pane| pane.id)
        .find(|id| *id != hinted)
        .expect("two panes");
    live.win.focus_pane_in_active_tab(other);
    live.settle();
    assert!(!open_in(&live, hinted));
}

#[test]
fn a_pane_taken_off_the_screen_leaves() {
    let mut live = Live::new(2);
    live.program_prints(b"1234");
    open_hints(&mut live);
    live.settle();
    let hinted = live.focused();
    live.win.tabs.switch_to(1).expect("a second tab");
    live.settle();
    live.win.tabs.switch_to(0).expect("the first tab");
    live.frame(Vec::new());
    assert!(!open_in(&live, hinted));
}

#[test]
fn the_screen_changing_under_a_dialog_leaves_the_mode_open() {
    let mut harness = ShowHarness::new();
    let mut live = Live::new(1);
    publish(&mut live, harness.feed(b"1234"));
    open_hints(&mut live);
    live.settle();
    live.gui.about_window_open = true;
    live.settle();
    publish(&mut live, harness.feed(b"\x1b[2J\x1b[Hgone"));
    let ran = live.settle();
    assert!(is_open(&live));
    assert_nothing_painted(&ran);
    live.gui.about_window_open = false;
    let ran = live.settle();
    assert!(is_open(&live));
    assert_eq!(tags(&ran), []);
    assert_eq!(footer(&ran), Some(NOTHING_LEFT));
    live.stroke(TestKey::ESCAPE, KeyStroke::Press);
    assert!(!is_open(&live));
}

// ── Something else has the keyboard ─────────────────────────────

/// Neither a tag nor a footer.
#[track_caller]
fn assert_nothing_painted(ran: &Ran) {
    assert_eq!((tags(ran), footer(ran)), (Vec::new(), None));
}

/// Open the dialog that renames the tab, which Enter answers.
fn open_rename(live: &mut Live) -> Ran {
    live.gui
        .apply_deferred_action(KeyAction::RenameTab, &mut live.win, window_id());
    live.settle()
}

/// Whether hints mode asked for the frame now being drawn, or a later one.
fn hints_asked_for_a_frame(live: &Live) -> bool {
    live.ctx
        .repaint_causes()
        .iter()
        .any(|cause| cause.file.ends_with("surface.rs") && cause.file.contains("hints"))
}

/// What is on screen when something takes the keyboard.
#[derive(Debug, Clone, Copy)]
enum Showing {
    Tags,
    Question,
}

/// A window in hints mode, showing `showing`.
fn showing(program: &[u8], showing: Showing) -> (Live, Ran) {
    let output = link("https://a.example/x", "here");
    // Two tabs, so that there is a tab bar to rename one in.
    let mut live = Live::new(2);
    live.program_prints([program, output.as_bytes()].concat().as_slice());
    open_hints(&mut live);
    live.settle();
    live.keys_sent();
    if matches!(showing, Showing::Question) {
        type_word(&mut live, "a");
        live.frame(typed_with(Key::A, "a", Modifiers::SHIFT));
    }
    let ran = live.settle();
    match showing {
        Showing::Tags => assert_eq!(tags(&ran).len(), 1, "setup"),
        Showing::Question => assert!(offers_enter(&ran), "setup"),
    }
    (live, ran)
}

/// The overlay is back as `before` had it, and a question can be answered.
fn assert_back(live: &mut Live, before: &Ran, what: Showing) {
    let ran = live.settle();
    assert_eq!(tags(&ran), tags(before), "{what:?}");
    assert_eq!(footer(&ran), footer(before), "{what:?}");
    if matches!(what, Showing::Question) {
        let ran = live.stroke(TestKey::ENTER, KeyStroke::Press);
        assert_eq!(ran.opened, ["https://a.example/x"]);
    }
}

#[test]
fn a_dialog_hides_the_overlay_and_its_answer_opens_nothing() {
    for program in PROGRAMS {
        for what in [Showing::Tags, Showing::Question] {
            let context = format!("{program:?}, {what:?}");
            let (mut live, before) = showing(program, what);
            let ran = open_rename(&mut live);
            assert_nothing_painted(&ran);
            live.frame(Vec::new());
            assert!(hints_asked_for_a_frame(&live), "{context}");

            let ran = live.stroke(TestKey::ENTER, KeyStroke::Press);
            live.stroke(TestKey::ENTER, KeyStroke::Release);
            assert_eq!(ran.opened, Vec::<String>::new(), "{context}");
            assert!(is_open(&live), "{context}");
            assert_eq!(live.keys_sent(), [], "{context}");
            assert_back(&mut live, &before, what);
            assert_eq!(live.keys_sent(), [], "{context}");
        }
    }
}

#[test]
fn an_enter_in_the_first_frame_after_a_dialog_closes_opens_nothing() {
    let (mut live, _) = showing(b"", Showing::Question);
    live.gui.about_window_open = true;
    let ran = live.settle();
    assert_nothing_painted(&ran);
    // Gone before the frame that holds the Enter.
    live.gui.about_window_open = false;
    let ran = live.stroke(TestKey::ENTER, KeyStroke::Press);
    assert_eq!(ran.opened, Vec::<String>::new());
    assert!(offers_enter(&ran), "that frame shows the question");
    live.stroke(TestKey::ENTER, KeyStroke::Release);
    let ran = live.stroke(TestKey::ENTER, KeyStroke::Press);
    assert_eq!(ran.opened, ["https://a.example/x"]);
}

#[test]
fn the_search_bar_taking_the_keyboard_hides_the_overlay() {
    for what in [Showing::Tags, Showing::Question] {
        let (mut live, before) = showing(b"", what);
        let focused = live.focused();
        PaneSurface::SearchBar.open(&mut live.pane_mut(focused).view_state);
        let ran = live.settle();
        assert_nothing_painted(&ran);
        let ran = live.stroke(TestKey::ENTER, KeyStroke::Press);
        live.stroke(TestKey::ENTER, KeyStroke::Release);
        assert_eq!(ran.opened, Vec::<String>::new(), "{what:?}");
        live.stroke(TestKey::ESCAPE, KeyStroke::Press);
        live.stroke(TestKey::ESCAPE, KeyStroke::Release);
        assert!(!live.pane(focused).view_state.search_state.is_open, "setup");
        assert!(is_open(&live), "{what:?}");
        assert_back(&mut live, &before, what);
        assert_eq!(live.keys_sent(), [], "{what:?}");
    }
}

// ── When output takes the tags ──────────────────────────────────

/// What a program does that takes every tag.
#[derive(Debug, Clone, Copy)]
enum Loss {
    Cleared,
    Reflow,
    OtherScreen,
}

/// Two panes with every key broadcast to both, the focused one showing a link,
/// with the first letter of its tag typed, and then `loss`.
fn emptied(program: &[u8], loss: Loss) -> (Live, Ran) {
    let mut live = Live::split();
    live.settle();
    let (mut emulator, _rx) = TerminalEmulator::new_headless(None);
    emulator.set_win_size(40, 6, 8, 16).expect("a usable size");
    emulator.handle_incoming_data(program);
    emulator.handle_incoming_data(link("https://a.example/", "https://a.example/").as_bytes());
    publish(&mut live, emulator.build_snapshot());
    live.win.tabs.active_tab_mut().broadcast_input = true;
    live.settle();
    open_hints(&mut live);
    live.settle();
    let ran = type_word(&mut live, "a");
    assert!(footer(&ran[0]).is_some(), "setup");
    live.keys_sent();
    match loss {
        Loss::Cleared => emulator.handle_incoming_data(b"\x1b[2J"),
        Loss::Reflow => emulator.set_win_size(30, 6, 8, 16).expect("a usable size"),
        Loss::OtherScreen => emulator.handle_incoming_data(b"\x1b[?1049h"),
    }
    publish(&mut live, emulator.build_snapshot());
    let ran = live.settle();
    (live, ran)
}

#[test]
fn keys_typed_after_the_tags_have_gone_reach_nothing() {
    for program in PROGRAMS {
        for loss in [Loss::Cleared, Loss::Reflow, Loss::OtherScreen] {
            let context = format!("{program:?}, {loss:?}");
            let (mut live, ran) = emptied(program, loss);
            assert_eq!(tags(&ran), [], "{context}");
            assert_eq!(footer(&ran), Some(NOTHING_LEFT), "{context}");
            for events in [
                typed_with(Key::A, "a", Modifiers::NONE),
                typed_with(Key::A, "a", Modifiers::SHIFT),
                typed_with(Key::S, "s", Modifiers::NONE),
                vec![key(Key::Enter, true), key(Key::Enter, false)],
            ] {
                let ran = live.frame(events);
                assert_eq!(
                    (ran.copied, ran.opened),
                    (Vec::new(), Vec::new()),
                    "{context}"
                );
            }
            type_word(&mut live, "qz");
            live.stroke(TestKey::ENTER, KeyStroke::Press);
            live.stroke(TestKey::ENTER, KeyStroke::Release);
            assert!(is_open(&live), "{context}");
            assert_eq!(live.keys_sent(), [], "{context}");

            live.stroke(TestKey::ESCAPE, KeyStroke::Press);
            live.stroke(TestKey::ESCAPE, KeyStroke::Release);
            assert!(!is_open(&live), "{context}");
            assert_eq!(live.keys_sent(), [], "{context}");
            live.stroke(TestKey::letter('q'), KeyStroke::Press);
            assert!(live.keys_sent().len() >= 2, "{context}");
        }
    }
}

#[test]
fn a_click_a_wheel_turn_and_a_change_of_pane_leave_an_emptied_mode() {
    let at = egui::pos2(30.0, 50.0);
    for leave in [
        vec![press(at, PointerButton::Primary, true, Modifiers::NONE)],
        vec![wheel()],
        Vec::new(),
    ] {
        let (mut live, _) = emptied(b"", Loss::Cleared);
        let hinted = live.focused();
        assert!(open_in(&live, hinted), "setup");
        if leave.is_empty() {
            let other = live
                .panes
                .iter()
                .map(|(id, _)| *id)
                .find(|id| *id != hinted);
            live.win.focus_pane_in_active_tab(other.expect("two panes"));
            live.settle();
        } else {
            live.frame(vec![Event::PointerMoved(at)]);
            live.frame(leave.clone());
        }
        assert!(!open_in(&live, hinted), "{leave:?}");
    }
}
