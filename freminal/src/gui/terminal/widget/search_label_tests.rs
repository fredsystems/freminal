// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What the search bar says, read from what whole frames paint. The search
//! runs on one frame and the bar is drawn on every frame, so a label built
//! from anything but lasting state shows once and is gone.

use std::sync::Arc;

use freminal_terminal_emulator::snapshot::TerminalSnapshot;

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
    search.cached_full_buffer = Some(Arc::new("hello".chars().map(Into::into).collect()));
    search.cached_full_buffer_widths = Arc::new(vec![1; 5]);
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
