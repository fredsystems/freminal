// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Sequences freminal recognises and deliberately ignores (DECLL, DECSMBV) log
//! at debug, not as unhandled, and leave their neighbours alone.

mod vttest_common;
use freminal_common::cursor::CursorVisualStyle;
use freminal_terminal_emulator::log_capture::{capture, warnings};
use vttest_common::VtTestHelper;

#[test]
fn decll_and_decsmbv_do_nothing_and_do_not_warn() {
    for seq in [
        &b"\x1b[q"[..],
        b"\x1b[1q",
        b"\x1b[0;1q",
        b"\x1b[5 u",
        b"\x1b[ u",
    ] {
        let mut h = VtTestHelper::new_default();
        h.feed(b"\x1b[6 q\x1b[3;4H");
        let events = capture(|| h.feed(seq));
        assert!(warnings(&events).is_empty(), "{seq:?}: {events:?}");
        assert!(
            events
                .iter()
                .any(|(_, m)| m.contains("intentionally ignored")),
            "{seq:?} must say it is ignored: {events:?}"
        );
        h.assert_cursor_pos(3, 2);
        assert_eq!(
            h.state.handler.cursor_visual_style(),
            CursorVisualStyle::VerticalLineCursorSteady,
            "{seq:?} must not touch the cursor style"
        );
        h.feed(b"X");
        assert_eq!(h.screen_text()[2], "   X", "{seq:?} prints nothing");
    }
}

#[test]
fn neighbouring_routes_are_unaffected() {
    let mut h = VtTestHelper::new_default();
    // DECSCUSR still sets a style; SCORC (`CSI u`) still restores a saved cursor.
    h.feed(b"\x1b[4 q");
    assert_eq!(
        h.state.handler.cursor_visual_style(),
        CursorVisualStyle::UnderlineCursorSteady
    );
    h.feed(b"\x1b[3;5H\x1b[s\x1b[10;10H\x1b[u");
    h.assert_cursor_pos(4, 2);
    // Kitty keyboard query still answers.
    let _ = h.drain_pty_writes();
    h.feed(b"\x1b[?u");
    assert_eq!(h.drain_pty_writes_concatenated(), b"\x1b[?0u");
}
