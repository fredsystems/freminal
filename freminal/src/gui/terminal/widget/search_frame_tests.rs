// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Search as whole frames show it: what the bar says, and what becomes of the
//! PTY thread's replies. The search runs on one frame and the bar is drawn on
//! every frame, so a label built from anything but lasting state shows once and
//! is gone.

use freminal_common::buffer_states::{cluster_table::ClusterTableView, tchar::TChar};
use freminal_terminal_emulator::snapshot::TerminalSnapshot;

use crate::gui::search_engine::SearchText;
use crate::gui::test_support::ShowHarness;

/// A pane with search open over a cached one-line corpus reading "hello", after
/// the frame that ran the search. That frame paints no text of the bar's: egui
/// only measures a new area on its first frame.
fn searching(harness: &mut ShowHarness, query: &str) -> TerminalSnapshot {
    let snap = harness.feed(b"hello");
    let search = &mut harness.view_state.search_state;
    search.is_open = true;
    search.regex_mode = true;
    query.clone_into(&mut search.query);
    let chars: Vec<TChar> = "hello".chars().map(Into::into).collect();
    search.cached_text = Some(SearchText::extract(
        &chars,
        &[1; 5],
        &ClusterTableView::default(),
        snap.extent().row_base,
    ));
    search.last_known_extent = Some(snap.extent());
    harness.show_frame(&snap, Vec::new());
    assert!(!harness.view_state.search_state.needs_refresh());
    snap
}

fn painted(harness: &ShowHarness, text: &str) -> bool {
    harness.text_paints.iter().any(|(_, t, _)| t == text)
}

#[test]
fn a_pattern_error_is_painted_on_every_frame_and_not_as_no_matches() {
    let mut harness = ShowHarness::new();
    let snap = searching(&mut harness, "(hello");
    for frame in 2..=4 {
        harness.show_frame(&snap, Vec::new());
        assert!(
            painted(&harness, "Invalid pattern: unclosed group"),
            "frame {frame}: {:?}",
            harness.text_paints
        );
        assert!(!painted(&harness, "No matches"), "frame {frame}");
    }

    harness.view_state.search_state.query.push(')');
    harness.show_frame(&snap, Vec::new());
    assert!(!painted(&harness, "Invalid pattern: unclosed group"));
    assert!(painted(&harness, "1/1"), "{:?}", harness.text_paints);
}

#[test]
fn a_search_that_finds_nothing_says_so_on_every_frame() {
    let mut harness = ShowHarness::new();
    let snap = searching(&mut harness, "absent");
    for frame in 2..=3 {
        harness.show_frame(&snap, Vec::new());
        assert!(painted(&harness, "No matches"), "frame {frame}");
    }
}

#[test]
fn a_frame_with_search_open_searches_the_reply_it_takes() {
    let mut harness = ShowHarness::new();
    let snap = harness.feed(b"hello");
    harness.view_state.search_state.is_open = true;
    harness.view_state.search_state.query = "ell".to_owned();

    harness.send_search_reply();
    harness.show_frame(&snap, Vec::new());

    assert_eq!(harness.unread_search_replies(), 0);
    assert_eq!(harness.view_state.search_state.matches.len(), 1);
}

/// A reply left in the channel would keep a copy of the whole scrollback alive
/// until search was next opened.
#[test]
fn a_frame_with_search_closed_throws_a_late_reply_away() {
    let mut harness = ShowHarness::new();
    let snap = harness.feed(b"hello");
    assert!(!harness.view_state.search_state.is_open);

    harness.send_search_reply();
    assert_eq!(harness.unread_search_replies(), 1);
    harness.show_frame(&snap, Vec::new());

    assert_eq!(harness.unread_search_replies(), 0);
    assert!(harness.view_state.search_state.cached_text.is_none());
}
