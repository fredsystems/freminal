// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! End-to-end DECRPM (DEC Private Mode Report) integration tests.
//!
//! These tests exercise the full pipeline: raw escape bytes → parser →
//! `TerminalState::handle_incoming_data` → DECRPM response on the PTY
//! write channel.  They cover modes owned by `TerminalState` (synced in
//! the mode-sync loop in `internal.rs`), complementing the handler-owned
//! mode query tests in `freminal-buffer/tests/terminal_handler_integration.rs`.

use crossbeam_channel::Receiver;
use freminal_common::config::ThemeMode;
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

/// Create a `TerminalState` and return it along with the PTY write receiver
/// so we can inspect DECRPM responses.
fn make_state() -> (TerminalState, Receiver<PtyWrite>) {
    let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
    let state = TerminalState::new(tx, None);
    (state, rx)
}

/// Drain all pending `PtyWrite::Write` messages from the channel, concatenate
/// the bytes, and return as a `String`.  Non-`Write` variants are ignored.
// Test helper; not a #[test] fn, so clippy.toml's allow-*-in-tests does not cover it.
#[allow(clippy::expect_used)]
fn drain_pty_writes(rx: &Receiver<PtyWrite>) -> String {
    let mut buf = Vec::new();
    while let Ok(msg) = rx.try_recv() {
        if let PtyWrite::Write(bytes) = msg {
            buf.extend_from_slice(&bytes);
        }
    }
    String::from_utf8(buf).expect("PTY responses must be valid UTF-8")
}

/// Feed raw bytes and return the concatenated PTY response.
fn feed_and_collect(state: &mut TerminalState, rx: &Receiver<PtyWrite>, input: &[u8]) -> String {
    // Drain any prior writes (e.g. from mode-set producing DA responses)
    let _ = drain_pty_writes(rx);
    state.handle_incoming_data(input);
    drain_pty_writes(rx)
}

// ═══════════════════════════════════════════════════════════════════════════
// DECCKM (?1)
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn decrpm_decckm_default_is_reset() {
    let (mut state, rx) = make_state();
    // DECRQM for ?1: ESC[?1$p
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?1$p");
    assert_eq!(resp, "\x1b[?1;2$y", "DECCKM default (Ansi) → Ps=2 (reset)");
}

#[test]
fn decrpm_decckm_after_enable() {
    let (mut state, rx) = make_state();
    // Enable DECCKM: ESC[?1h
    let _ = feed_and_collect(&mut state, &rx, b"\x1b[?1h");
    // Query
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?1$p");
    assert_eq!(
        resp, "\x1b[?1;1$y",
        "DECCKM after enable (Application) → Ps=1 (set)"
    );
}

#[test]
fn decrpm_decckm_enable_then_disable() {
    let (mut state, rx) = make_state();
    // Enable then disable
    let _ = feed_and_collect(&mut state, &rx, b"\x1b[?1h");
    let _ = feed_and_collect(&mut state, &rx, b"\x1b[?1l");
    // Query
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?1$p");
    assert_eq!(resp, "\x1b[?1;2$y", "DECCKM after disable → Ps=2 (reset)");
}

// ═══════════════════════════════════════════════════════════════════════════
// Bracketed Paste (?2004)
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn decrpm_bracketed_paste_default_is_reset() {
    let (mut state, rx) = make_state();
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?2004$p");
    assert_eq!(
        resp, "\x1b[?2004;2$y",
        "Bracketed paste default → Ps=2 (reset)"
    );
}

#[test]
fn decrpm_bracketed_paste_after_enable() {
    let (mut state, rx) = make_state();
    let _ = feed_and_collect(&mut state, &rx, b"\x1b[?2004h");
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?2004$p");
    assert_eq!(
        resp, "\x1b[?2004;1$y",
        "Bracketed paste after enable → Ps=1 (set)"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// DECSCNM (?5)
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn decrpm_decscnm_default_is_reset() {
    let (mut state, rx) = make_state();
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?5$p");
    assert_eq!(
        resp, "\x1b[?5;2$y",
        "DECSCNM default (normal display) → Ps=2 (reset)"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// DECARM (?8)
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn decrpm_decarm_default_is_set() {
    let (mut state, rx) = make_state();
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?8$p");
    assert_eq!(
        resp, "\x1b[?8;1$y",
        "DECARM default (repeat keys) → Ps=1 (set)"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// XtMseWin / Focus Events (?1004)
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn decrpm_xtmsewin_default_is_reset() {
    let (mut state, rx) = make_state();
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?1004$p");
    assert_eq!(
        resp, "\x1b[?1004;2$y",
        "XtMseWin default (disabled) → Ps=2 (reset)"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// Reverse Wrap Around (?45)
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn decrpm_reverse_wrap_around_default_is_reset() {
    let (mut state, rx) = make_state();
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?45$p");
    assert_eq!(
        resp, "\x1b[?45;2$y",
        "Reverse wrap around default (xterm `reverseWrap` = false) → Ps=2 (reset)"
    );
}

#[test]
fn backspace_at_column_zero_does_not_wrap_until_mode_45_is_set() {
    let (mut state, _rx) = make_state();
    let width = state.handler.win_size().0;
    let last_col = width - 1;

    // One more cell than a row holds, then CR: autowrap continues the line on
    // the second row and the cursor is at its column 0. The row must be
    // soft-wrapped: mode 45 alone wraps only into a row that autowrap
    // continued from the row above (xterm's `CursorBack`), so a hard-broken
    // row (after CR LF) would leave the cursor in place.
    let mut data = vec![b'A'; width + 1];
    data.push(b'\r');
    state.handle_incoming_data(&data);
    let before = state.handler.cursor_pos();
    assert_eq!((before.x, before.y), (0, 1));

    // BS at column 0 with reverse wrap off (the default): the cursor stays put.
    state.handle_incoming_data(b"\x08");
    let after = state.handler.cursor_pos();
    assert_eq!(
        (after.x, after.y),
        (0, 1),
        "BS at column 0 must not reverse-wrap by default"
    );

    // After CSI ? 45 h the same BS wraps to the last column of the previous row.
    state.handle_incoming_data(b"\x1b[?45h\x08");
    let wrapped = state.handler.cursor_pos();
    assert_eq!(
        (wrapped.x, wrapped.y),
        (last_col, 0),
        "BS at column 0 must reverse-wrap once ?45 is set"
    );
}

/// `?45` is handler-owned, so the `TerminalModes` table in
/// `querying_a_terminal_state_mode_never_changes_stored_modes` cannot see it:
/// prove observably that a query reports the set state and leaves it set.
#[test]
fn querying_reverse_wrap_around_reports_and_keeps_the_set_state() {
    let (mut state, rx) = make_state();
    let width = state.handler.win_size().0;
    let last_col = width - 1;
    // One more cell than a row holds, then CR: the second row is soft-wrapped,
    // which is the only kind of row mode 45 alone wraps into (xterm's
    // `CursorBack`); a row after CR LF would leave the cursor in place.
    let mut data = vec![b'A'; width + 1];
    data.push(b'\r');
    state.handle_incoming_data(&data);
    state.handle_incoming_data(b"\x1b[?45h");
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?45$p");
    assert_eq!(resp, "\x1b[?45;1$y", "?45 after set → Ps=1");

    state.handle_incoming_data(b"\x08");
    let wrapped = state.handler.cursor_pos();
    assert_eq!(
        (wrapped.x, wrapped.y),
        (last_col, 0),
        "a DECRQM must not switch reverse wrap off"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// Synchronized Updates (?2026)
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn decrpm_synchronized_updates_default_is_reset() {
    let (mut state, rx) = make_state();
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?2026$p");
    assert_eq!(
        resp, "\x1b[?2026;2$y",
        "Synchronized updates default → Ps=2 (reset)"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// Integration: set mode, query, verify response
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn decrpm_integration_set_then_query_multiple_modes() {
    let (mut state, rx) = make_state();

    // Enable bracketed paste and DECCKM
    let _ = feed_and_collect(&mut state, &rx, b"\x1b[?2004h\x1b[?1h");

    // Query both — send as separate sequences
    let resp1 = feed_and_collect(&mut state, &rx, b"\x1b[?2004$p");
    assert_eq!(
        resp1, "\x1b[?2004;1$y",
        "Bracketed paste must report set after enable"
    );

    let resp2 = feed_and_collect(&mut state, &rx, b"\x1b[?1$p");
    assert_eq!(resp2, "\x1b[?1;1$y", "DECCKM must report set after enable");
}

// ═══════════════════════════════════════════════════════════════════════════
// ?2031 Theming — DECRPM queries
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn decrpm_theming_default_dark_locked() {
    // Default theme_mode is Dark → Ps=2 (permanently reset / dark locked)
    let (mut state, rx) = make_state();
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?2031$p");
    assert_eq!(
        resp, "\x1b[?2031;2$y",
        "Default Dark theme_mode → Ps=2 (permanently reset)"
    );
}

#[test]
fn decrpm_theming_light_locked() {
    let (mut state, rx) = make_state();
    state.modes.theme_mode = ThemeMode::Light;
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?2031$p");
    assert_eq!(
        resp, "\x1b[?2031;1$y",
        "Light theme_mode → Ps=1 (permanently set)"
    );
}

#[test]
fn decrpm_theming_auto_dark_active() {
    use freminal_common::buffer_states::modes::theme::Theming;
    let (mut state, rx) = make_state();
    state.modes.theme_mode = ThemeMode::Auto;
    state.modes.theming = Theming::Dark;
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?2031$p");
    assert_eq!(
        resp, "\x1b[?2031;4$y",
        "Auto mode with dark active → Ps=4 (temporarily reset)"
    );
}

#[test]
fn decrpm_theming_auto_light_active() {
    use freminal_common::buffer_states::modes::theme::Theming;
    let (mut state, rx) = make_state();
    state.modes.theme_mode = ThemeMode::Auto;
    state.modes.theming = Theming::Light;
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?2031$p");
    assert_eq!(
        resp, "\x1b[?2031;3$y",
        "Auto mode with light active → Ps=3 (temporarily set)"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// ?2031 Theming — DECSET/DECRST honoured only when Auto
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn theming_decset_ignored_when_dark_locked() {
    use freminal_common::buffer_states::modes::theme::Theming;
    let (mut state, rx) = make_state();
    // Default is Dark (locked).  DECSET ?2031 should be ignored.
    let _ = feed_and_collect(&mut state, &rx, b"\x1b[?2031h");
    assert_eq!(
        state.modes.theming,
        Theming::Light,
        "Theming state must not change when theme_mode is Dark (locked)"
    );
}

#[test]
fn theming_decrst_ignored_when_light_locked() {
    use freminal_common::buffer_states::modes::theme::Theming;
    let (mut state, rx) = make_state();
    state.modes.theme_mode = ThemeMode::Light;
    state.modes.theming = Theming::Light;
    // DECRST ?2031 should be ignored when locked to Light.
    let _ = feed_and_collect(&mut state, &rx, b"\x1b[?2031l");
    assert_eq!(
        state.modes.theming,
        Theming::Light,
        "Theming state must not change when theme_mode is Light (locked)"
    );
}

#[test]
fn theming_decset_honoured_when_auto() {
    use freminal_common::buffer_states::modes::theme::Theming;
    let (mut state, rx) = make_state();
    state.modes.theme_mode = ThemeMode::Auto;
    state.modes.theming = Theming::Dark;
    // DECSET ?2031 → switch to Light
    let _ = feed_and_collect(&mut state, &rx, b"\x1b[?2031h");
    assert_eq!(
        state.modes.theming,
        Theming::Light,
        "DECSET ?2031 should switch to Light when theme_mode is Auto"
    );
}

#[test]
fn theming_decrst_honoured_when_auto() {
    use freminal_common::buffer_states::modes::theme::Theming;
    let (mut state, rx) = make_state();
    state.modes.theme_mode = ThemeMode::Auto;
    state.modes.theming = Theming::Light;
    // DECRST ?2031 → switch to Dark
    let _ = feed_and_collect(&mut state, &rx, b"\x1b[?2031l");
    assert_eq!(
        state.modes.theming,
        Theming::Dark,
        "DECRST ?2031 should switch to Dark when theme_mode is Auto"
    );
}

#[test]
fn theming_set_then_query_auto_mode() {
    use freminal_common::buffer_states::modes::theme::Theming;
    let (mut state, rx) = make_state();
    state.modes.theme_mode = ThemeMode::Auto;
    state.modes.theming = Theming::Dark;

    // DECSET ?2031 → switch to Light, then query
    let _ = feed_and_collect(&mut state, &rx, b"\x1b[?2031h");
    assert_eq!(state.modes.theming, Theming::Light);

    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?2031$p");
    assert_eq!(
        resp, "\x1b[?2031;3$y",
        "After DECSET in Auto mode → Ps=3 (temporarily set / light)"
    );

    // DECRST ?2031 → switch back to Dark, then query
    let _ = feed_and_collect(&mut state, &rx, b"\x1b[?2031l");
    assert_eq!(state.modes.theming, Theming::Dark);

    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?2031$p");
    assert_eq!(
        resp, "\x1b[?2031;4$y",
        "After DECRST in Auto mode → Ps=4 (temporarily reset / dark)"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// C1 framing of replies (S8C1T / S7C1T)
//
// Every DECRPM and the `CSI ? u` reply is framed by the handler, so the
// introducer follows the S8C1T state regardless of which layer owns the mode.
// ═══════════════════════════════════════════════════════════════════════════

/// Feed raw bytes and return the concatenated PTY response as raw bytes
/// (8-bit replies contain `0x9B`, which is not valid UTF-8 on its own).
fn feed_and_collect_bytes(
    state: &mut TerminalState,
    rx: &Receiver<PtyWrite>,
    input: &[u8],
) -> Vec<u8> {
    let mut buf = Vec::new();
    while let Ok(msg) = rx.try_recv() {
        if let PtyWrite::Write(bytes) = msg {
            buf.extend_from_slice(&bytes);
        }
    }
    buf.clear();
    state.handle_incoming_data(input);
    while let Ok(msg) = rx.try_recv() {
        if let PtyWrite::Write(bytes) = msg {
            buf.extend_from_slice(&bytes);
        }
    }
    buf
}

/// `true` if `haystack` contains the two-byte 7-bit CSI introducer `ESC [`.
fn contains_7bit_csi(haystack: &[u8]) -> bool {
    haystack.windows(2).any(|w| w == b"\x1b[")
}

/// DECRQM queries covering a handler-owned mode (`?7`), a `TerminalState`-owned
/// mode (`?2004`) and `?2031`, with the 7-bit replies they must produce.
const FRAMING_QUERIES: [(&[u8], &[u8]); 3] = [
    (b"\x1b[?7$p", b"\x1b[?7;1$y"),
    (b"\x1b[?2004$p", b"\x1b[?2004;2$y"),
    (b"\x1b[?2031$p", b"\x1b[?2031;2$y"),
];

#[test]
fn decrpm_in_8bit_mode_uses_0x9b_and_no_esc_bracket() {
    for (query, seven_bit) in FRAMING_QUERIES {
        let (mut state, rx) = make_state();
        state.handle_incoming_data(b"\x1b G"); // S8C1T
        let resp = feed_and_collect_bytes(&mut state, &rx, query);

        // The 8-bit reply is the 7-bit reply with `ESC [` collapsed to 0x9B.
        let mut expected = vec![0x9B];
        expected.extend_from_slice(&seven_bit[2..]);
        assert_eq!(
            resp,
            expected,
            "query {:?}: expected 8-bit framed reply, got {resp:?}",
            String::from_utf8_lossy(query)
        );
        assert_eq!(resp.first(), Some(&0x9B));
        assert!(
            !contains_7bit_csi(&resp),
            "query {:?}: reply must not contain ESC [, got {resp:?}",
            String::from_utf8_lossy(query)
        );
    }
}

#[test]
fn decrpm_in_7bit_mode_is_byte_identical_to_legacy_framing() {
    for (query, seven_bit) in FRAMING_QUERIES {
        let (mut state, rx) = make_state();
        let resp = feed_and_collect_bytes(&mut state, &rx, query);
        assert_eq!(
            resp,
            seven_bit,
            "query {:?}: 7-bit reply changed",
            String::from_utf8_lossy(query)
        );
    }
}

#[test]
fn decrpm_returns_to_7bit_framing_after_s7c1t() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b G"); // S8C1T
    state.handle_incoming_data(b"\x1b F"); // S7C1T
    let resp = feed_and_collect_bytes(&mut state, &rx, b"\x1b[?2004$p");
    assert_eq!(resp, b"\x1b[?2004;2$y");
}

#[test]
fn decrpm_mouse_query_in_8bit_mode_uses_0x9b() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b G"); // S8C1T
    let resp = feed_and_collect_bytes(&mut state, &rx, b"\x1b[?1006$p");
    assert_eq!(resp, b"\x9b?1006;2$y");
}

#[test]
fn decrpm_unknown_mode_in_8bit_mode_uses_0x9b() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b G"); // S8C1T
    let resp = feed_and_collect_bytes(&mut state, &rx, b"\x1b[?9999$p");
    assert_eq!(resp, b"\x9b?9999;0$y");
    assert!(!contains_7bit_csi(&resp));
}

#[test]
fn decrpm_unknown_mode_in_7bit_mode_is_unchanged() {
    let (mut state, rx) = make_state();
    let resp = feed_and_collect_bytes(&mut state, &rx, b"\x1b[?9999$p");
    assert_eq!(resp, b"\x1b[?9999;0$y");
}

#[test]
fn decrpm_unknown_ansi_mode_in_7bit_mode_has_no_question_mark() {
    let (mut state, rx) = make_state();
    let resp = feed_and_collect_bytes(&mut state, &rx, b"\x1b[99$p");
    assert_eq!(resp, b"\x1b[99;0$y");
}

#[test]
fn decrpm_unknown_ansi_mode_in_8bit_mode_has_no_question_mark() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b G"); // S8C1T
    let resp = feed_and_collect_bytes(&mut state, &rx, b"\x1b[99$p");
    assert_eq!(resp, b"\x9b99;0$y");
    assert!(!contains_7bit_csi(&resp));
}

#[test]
fn decrpm_unknown_ansi_and_dec_modes_with_same_number_are_distinct() {
    let (mut state, rx) = make_state();
    let ansi = feed_and_collect_bytes(&mut state, &rx, b"\x1b[9999$p");
    let dec = feed_and_collect_bytes(&mut state, &rx, b"\x1b[?9999$p");
    assert_eq!(ansi, b"\x1b[9999;0$y");
    assert_eq!(dec, b"\x1b[?9999;0$y");
}

#[test]
fn kitty_keyboard_query_in_8bit_mode_is_0x9b_question_flags_u() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b G"); // S8C1T
    let resp = feed_and_collect_bytes(&mut state, &rx, b"\x1b[?u");
    assert_eq!(resp, b"\x9b?0u");
}

#[test]
fn kitty_keyboard_query_in_7bit_mode_is_unchanged() {
    let (mut state, rx) = make_state();
    let resp = feed_and_collect_bytes(&mut state, &rx, b"\x1b[?u");
    assert_eq!(resp, b"\x1b[?0u");
}

#[test]
fn decrpm_on_disconnected_channel_does_not_panic() {
    let (mut state, rx) = make_state();
    drop(rx);
    // Handler-owned, state-owned and ?2031 replies must all be dropped quietly.
    state.handle_incoming_data(b"\x1b[?7$p\x1b[?2004$p\x1b[?2031$p");
}

// ═══════════════════════════════════════════════════════════════════════════
// Alternate screen: ?47 / ?1047 report their own mode number
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn decrpm_alt_screen_1047_reports_own_mode_number() {
    let (mut state, rx) = make_state();
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?1047$p");
    assert_eq!(resp, "\x1b[?1047;2$y", "?1047 on primary → Ps=2");

    state.handle_incoming_data(b"\x1b[?1047h");
    assert!(
        state.handler.is_alternate_screen(),
        "?1047h must still enter the alternate screen"
    );
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?1047$p");
    assert_eq!(resp, "\x1b[?1047;1$y", "?1047 on alternate → Ps=1");

    state.handle_incoming_data(b"\x1b[?1047l");
    assert!(
        !state.handler.is_alternate_screen(),
        "?1047l must still leave the alternate screen"
    );
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?1047$p");
    assert_eq!(resp, "\x1b[?1047;2$y");
}

#[test]
fn decrpm_alt_screen_47_still_reports_47() {
    let (mut state, rx) = make_state();
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?47$p");
    assert_eq!(resp, "\x1b[?47;2$y");
    state.handle_incoming_data(b"\x1b[?47h");
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?47$p");
    assert_eq!(resp, "\x1b[?47;1$y");
}

// ═══════════════════════════════════════════════════════════════════════════
// LNM (ANSI mode 20) — answered in the ANSI form `20;Ps$y`, without `?`
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn decrpm_lnm_default_is_reset_in_ansi_form() {
    let (mut state, rx) = make_state();
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[20$p");
    assert_eq!(resp, "\x1b[20;2$y", "LNM default → Ps=2, no `?` prefix");
}

#[test]
fn decrpm_lnm_after_set_is_set() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b[20h");
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[20$p");
    assert_eq!(resp, "\x1b[20;1$y");
}

#[test]
fn decrpm_lnm_after_reset_is_reset() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b[20h");
    state.handle_incoming_data(b"\x1b[20l");
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[20$p");
    assert_eq!(resp, "\x1b[20;2$y");
}

// ═══════════════════════════════════════════════════════════════════════════
// IRM (ANSI mode 4) — answered in the ANSI form `4;Ps$y`, without `?`
// ═══════════════════════════════════════════════════════════════════════════

/// Text of the first visible row, trailing spaces trimmed.
fn first_row_text(state: &TerminalState) -> String {
    let rows = state.handler.buffer().visible_rows(0);
    let text: String = rows[0]
        .characters()
        .iter()
        .map(|cell| cell.into_utf8(state.handler.buffer().clusters()))
        .collect();
    text.trim_end().to_string()
}

/// Write `X` over the start of a row holding `AB` and return what the row now
/// reads: `XAB` when IRM is active (insert), `XB` when it is not (replace).
fn write_x_at_column_one(state: &mut TerminalState) -> String {
    state.handle_incoming_data(b"\x1b[2J\x1b[H"); // clear screen, home
    state.handle_incoming_data(b"AB\x1b[1GX");
    first_row_text(state)
}

#[test]
fn decrpm_irm_default_is_reset_in_ansi_form() {
    let (mut state, rx) = make_state();
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[4$p");
    assert_eq!(resp, "\x1b[4;2$y", "IRM default (replace) → Ps=2, no `?`");
}

#[test]
fn decrpm_irm_after_set_is_set_and_insert_stays_active() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b[4h");
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[4$p");
    assert_eq!(resp, "\x1b[4;1$y");
    assert_eq!(
        write_x_at_column_one(&mut state),
        "XAB",
        "a DECRQM must not turn insert mode off"
    );
}

#[test]
fn decrpm_irm_after_reset_is_reset() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b[4h");
    state.handle_incoming_data(b"\x1b[4l");
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[4$p");
    assert_eq!(resp, "\x1b[4;2$y");
    assert_eq!(write_x_at_column_one(&mut state), "XB");
}

#[test]
fn decrpm_irm_in_8bit_mode_uses_0x9b() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b G"); // S8C1T
    let resp = feed_and_collect_bytes(&mut state, &rx, b"\x1b[4$p");
    assert_eq!(resp, b"\x9b4;2$y");
}

#[test]
fn irm_query_on_default_state_leaves_replace_mode() {
    let (mut state, rx) = make_state();
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[4$p");
    assert_eq!(resp, "\x1b[4;2$y");
    assert_eq!(write_x_at_column_one(&mut state), "XB");
}

// ═══════════════════════════════════════════════════════════════════════════
// DECSCLM (?4) — recognised but never settable: always "permanently reset"
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn decrpm_decsclm_default_is_permanently_reset() {
    let (mut state, rx) = make_state();
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?4$p");
    assert_eq!(resp, "\x1b[?4;4$y", "exactly one Ps=4 reply, nothing else");
}

#[test]
fn decrpm_decsclm_after_set_is_permanently_reset() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b[?4h");
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?4$p");
    assert_eq!(resp, "\x1b[?4;4$y");
}

#[test]
fn decrpm_decsclm_after_reset_is_permanently_reset() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b[?4h");
    state.handle_incoming_data(b"\x1b[?4l");
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?4$p");
    assert_eq!(resp, "\x1b[?4;4$y");
}

#[test]
fn decsclm_set_and_reset_produce_no_reply() {
    let (mut state, rx) = make_state();
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[?4h\x1b[?4l");
    assert_eq!(
        resp, "",
        "DECSET/DECRST of ?4 are not acted on and not answered"
    );
}

#[test]
fn decrpm_decsclm_in_8bit_mode_uses_0x9b() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b G"); // S8C1T
    let resp = feed_and_collect_bytes(&mut state, &rx, b"\x1b[?4$p");
    assert_eq!(resp, b"\x9b?4;4$y");
}

// ═══════════════════════════════════════════════════════════════════════════
// A DECRQM must never overwrite the stored state
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn lnm_query_after_set_leaves_line_feed_mode_set() {
    use freminal_common::buffer_states::modes::lnm::Lnm;

    let (mut state, rx) = make_state();
    let _ = feed_and_collect(&mut state, &rx, b"\x1b[20h");
    assert_eq!(state.modes.line_feed_mode, Lnm::NewLine);

    let resp = feed_and_collect(&mut state, &rx, b"\x1b[20$p");
    assert_eq!(resp, "\x1b[20;1$y", "LNM is set, so DECRQM reports Ps=1");
    assert_eq!(
        state.modes.line_feed_mode,
        Lnm::NewLine,
        "a DECRQM must not overwrite the stored LNM state"
    );
}

#[test]
fn lnm_query_on_default_state_leaves_line_feed_mode_reset() {
    use freminal_common::buffer_states::modes::lnm::Lnm;

    let (mut state, rx) = make_state();
    let resp = feed_and_collect(&mut state, &rx, b"\x1b[20$p");
    assert_eq!(resp, "\x1b[20;2$y");
    assert_eq!(state.modes.line_feed_mode, Lnm::LineFeed);
}

/// IRM lives on the handler rather than in `TerminalModes`, so the aggregate
/// check below cannot see it: prove the same invariant observably, in both
/// directions (a query must neither turn insert on nor turn it off).
#[test]
fn querying_irm_never_changes_insert_mode() {
    for (label, change, expected) in [
        ("insert stays on", &b"\x1b[4h"[..], "XAB"),
        ("replace stays on", &b"\x1b[4l"[..], "XB"),
    ] {
        let (mut state, rx) = make_state();
        let _ = feed_and_collect(&mut state, &rx, change);
        let resp = feed_and_collect(&mut state, &rx, b"\x1b[4$p");
        assert!(!resp.is_empty(), "{label}: the query must be answered");
        assert_eq!(
            write_x_at_column_one(&mut state),
            expected,
            "{label}: a DECRQM must not change the stored IRM state"
        );
    }
}

/// Every `TerminalState`-owned mode whose enum has a `Query` variant (or whose
/// query is routed through one): moving the mode off its default and then
/// querying it must leave the stored `TerminalModes` byte-for-byte unchanged.
#[test]
fn querying_a_terminal_state_mode_never_changes_stored_modes() {
    // (label, sequence that moves the mode off its default, DECRQM sequence)
    let cases: &[(&str, &[u8], &[u8])] = &[
        ("DECCKM ?1", b"\x1b[?1h", b"\x1b[?1$p"),
        ("DECSCNM ?5", b"\x1b[?5h", b"\x1b[?5$p"),
        ("DECARM ?8", b"\x1b[?8l", b"\x1b[?8$p"),
        ("X10 mouse ?9", b"\x1b[?9h", b"\x1b[?9$p"),
        ("LNM 20", b"\x1b[20h", b"\x1b[20$p"),
        ("DECNKM ?66", b"\x1b[?66h", b"\x1b[?66$p"),
        ("DECBKM ?67", b"\x1b[?67h", b"\x1b[?67$p"),
        ("X11 mouse ?1000", b"\x1b[?1000h", b"\x1b[?1000$p"),
        ("Button mouse ?1002", b"\x1b[?1002h", b"\x1b[?1002$p"),
        ("Any mouse ?1003", b"\x1b[?1003h", b"\x1b[?1003$p"),
        ("XtMseWin ?1004", b"\x1b[?1004h", b"\x1b[?1004$p"),
        ("UTF-8 mouse ?1005", b"\x1b[?1005h", b"\x1b[?1005$p"),
        ("SGR mouse ?1006", b"\x1b[?1006h", b"\x1b[?1006$p"),
        ("AlternateScroll ?1007", b"\x1b[?1007h", b"\x1b[?1007$p"),
        ("SGR-pixels mouse ?1016", b"\x1b[?1016h", b"\x1b[?1016$p"),
        ("BracketedPaste ?2004", b"\x1b[?2004h", b"\x1b[?2004$p"),
        ("SynchronizedUpdates ?2026", b"\x1b[?2026h", b"\x1b[?2026$p"),
        ("Theming ?2031", b"\x1b[?2031l", b"\x1b[?2031$p"),
    ];

    for (label, change, query) in cases {
        let (mut state, rx) = make_state();
        // ?2031 is only honoured when the theme mode is Auto.
        state.modes.theme_mode = ThemeMode::Auto;
        let default_modes = format!("{:?}", state.modes);

        let _ = feed_and_collect(&mut state, &rx, change);
        let changed = format!("{:?}", state.modes);
        assert_ne!(
            changed, default_modes,
            "{label}: the change sequence must move the stored state off its default"
        );

        let resp = feed_and_collect(&mut state, &rx, query);
        assert!(!resp.is_empty(), "{label}: the query must be answered");
        assert_eq!(
            format!("{:?}", state.modes),
            changed,
            "{label}: a DECRQM must not change the stored state"
        );
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// KAM (2), SRM (12), ?1001, ?1034: recognised, not implemented
// Set and reset change nothing and write nothing; DECRQM
// answers Ps=0, in the ANSI form for KAM/SRM and the DEC form for the rest.
// ═══════════════════════════════════════════════════════════════════════════

struct NotImplementedMode {
    label: &'static str,
    set: &'static [u8],
    reset: &'static [u8],
    query: &'static [u8],
    /// The 7-bit DECRPM reply.
    expected: &'static [u8],
}

const NOT_IMPLEMENTED_MODES: [NotImplementedMode; 4] = [
    NotImplementedMode {
        label: "KAM (2)",
        set: b"\x1b[2h",
        reset: b"\x1b[2l",
        query: b"\x1b[2$p",
        expected: b"\x1b[2;0$y",
    },
    NotImplementedMode {
        label: "SRM (12)",
        set: b"\x1b[12h",
        reset: b"\x1b[12l",
        query: b"\x1b[12$p",
        expected: b"\x1b[12;0$y",
    },
    NotImplementedMode {
        label: "?1001",
        set: b"\x1b[?1001h",
        reset: b"\x1b[?1001l",
        query: b"\x1b[?1001$p",
        expected: b"\x1b[?1001;0$y",
    },
    NotImplementedMode {
        label: "?1034",
        set: b"\x1b[?1034h",
        reset: b"\x1b[?1034l",
        query: b"\x1b[?1034$p",
        expected: b"\x1b[?1034;0$y",
    },
];

#[test]
fn not_implemented_modes_set_and_reset_write_nothing_and_change_nothing() {
    for mode in &NOT_IMPLEMENTED_MODES {
        let (label, set, reset) = (mode.label, mode.set, mode.reset);
        let (mut state, rx) = make_state();
        let before = format!("{:?}", state.modes);

        let set_reply = feed_and_collect_bytes(&mut state, &rx, set);
        assert!(set_reply.is_empty(), "{label}: set must not reply");
        assert_eq!(
            format!("{:?}", state.modes),
            before,
            "{label}: set must not change stored mode state"
        );

        let reset_reply = feed_and_collect_bytes(&mut state, &rx, reset);
        assert!(reset_reply.is_empty(), "{label}: reset must not reply");
        assert_eq!(
            format!("{:?}", state.modes),
            before,
            "{label}: reset must not change stored mode state"
        );
    }
}

#[test]
fn not_implemented_modes_decrqm_is_not_recognised_in_7bit_mode() {
    for mode in &NOT_IMPLEMENTED_MODES {
        let (label, set, reset, query, expected) =
            (mode.label, mode.set, mode.reset, mode.query, mode.expected);
        let (mut state, rx) = make_state();

        let default = feed_and_collect_bytes(&mut state, &rx, query);
        assert_eq!(default, expected, "{label}: default DECRQM");

        let _ = feed_and_collect_bytes(&mut state, &rx, set);
        let after_set = feed_and_collect_bytes(&mut state, &rx, query);
        assert_eq!(after_set, expected, "{label}: DECRQM after set");

        let _ = feed_and_collect_bytes(&mut state, &rx, reset);
        let after_reset = feed_and_collect_bytes(&mut state, &rx, query);
        assert_eq!(after_reset, expected, "{label}: DECRQM after reset");
    }
}

#[test]
fn not_implemented_ansi_modes_decrqm_in_8bit_mode_uses_0x9b_without_question_mark() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b G"); // S8C1T
    let kam = feed_and_collect_bytes(&mut state, &rx, b"\x1b[2$p");
    assert_eq!(kam, b"\x9b2;0$y");
    assert!(!contains_7bit_csi(&kam));
    let srm = feed_and_collect_bytes(&mut state, &rx, b"\x1b[12$p");
    assert_eq!(srm, b"\x9b12;0$y");
    assert!(!contains_7bit_csi(&srm));
}

#[test]
fn not_implemented_dec_modes_decrqm_in_8bit_mode_uses_0x9b_with_question_mark() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b G"); // S8C1T
    for (number, expected) in [
        ("1001", &b"\x9b?1001;0$y"[..]),
        ("1034", &b"\x9b?1034;0$y"[..]),
    ] {
        let query = format!("\x1b[?{number}$p");
        let resp = feed_and_collect_bytes(&mut state, &rx, query.as_bytes());
        assert_eq!(resp, expected, "?{number}");
        assert!(!contains_7bit_csi(&resp));
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// ?1035 (NumLock overrides keypad): permanently set.
// The GUI reads the NumLock state per keypad key, so the mode cannot be
// changed: set and reset write nothing and change nothing, and DECRQM answers
// Ps=3 whatever was requested.
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn numlock_overrides_keypad_decrqm_is_permanently_set_and_unaffected_by_set_and_reset() {
    let (mut state, rx) = make_state();
    let before = format!("{:?}", state.modes);

    let default = feed_and_collect_bytes(&mut state, &rx, b"\x1b[?1035$p");
    assert_eq!(default, b"\x1b[?1035;3$y", "default DECRQM");

    let set = feed_and_collect_bytes(&mut state, &rx, b"\x1b[?1035h");
    assert!(set.is_empty(), "set must not reply");
    let after_set = feed_and_collect_bytes(&mut state, &rx, b"\x1b[?1035$p");
    assert_eq!(after_set, b"\x1b[?1035;3$y", "DECRQM after set");

    let reset = feed_and_collect_bytes(&mut state, &rx, b"\x1b[?1035l");
    assert!(reset.is_empty(), "reset must not reply");
    let after_reset = feed_and_collect_bytes(&mut state, &rx, b"\x1b[?1035$p");
    assert_eq!(after_reset, b"\x1b[?1035;3$y", "DECRQM after reset");

    assert_eq!(
        format!("{:?}", state.modes),
        before,
        "set and reset must not change stored mode state"
    );
}

#[test]
fn numlock_overrides_keypad_decrqm_in_8bit_mode_uses_0x9b_with_question_mark() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b G"); // S8C1T
    let resp = feed_and_collect_bytes(&mut state, &rx, b"\x1b[?1035$p");
    assert_eq!(resp, b"\x9b?1035;3$y");
    assert!(!contains_7bit_csi(&resp));
}

// ═══════════════════════════════════════════════════════════════════════════
// ?1036 (meta sends escape) and ?1039 (alt sends escape).
// Real modes: DECRQM reports the stored state as Ps=1 / Ps=2. ?1036 defaults
// to set, ?1039 to reset, and both return to their defaults on RIS and DECSTR.
// ═══════════════════════════════════════════════════════════════════════════

struct AltEscapeMode {
    label: &'static str,
    set: &'static [u8],
    reset: &'static [u8],
    query: &'static [u8],
    /// The DECRPM reply in the default state.
    default_reply: &'static str,
    /// The sequence that leaves the default state, and the reply after it.
    away: &'static [u8],
    away_reply: &'static str,
}

const ALT_ESCAPE_MODES: [AltEscapeMode; 2] = [
    AltEscapeMode {
        label: "?1036",
        set: b"\x1b[?1036h",
        reset: b"\x1b[?1036l",
        query: b"\x1b[?1036$p",
        default_reply: "\x1b[?1036;1$y",
        away: b"\x1b[?1036l",
        away_reply: "\x1b[?1036;2$y",
    },
    AltEscapeMode {
        label: "?1039",
        set: b"\x1b[?1039h",
        reset: b"\x1b[?1039l",
        query: b"\x1b[?1039$p",
        default_reply: "\x1b[?1039;2$y",
        away: b"\x1b[?1039h",
        away_reply: "\x1b[?1039;1$y",
    },
];

#[test]
fn alt_escape_modes_report_their_defaults() {
    for mode in &ALT_ESCAPE_MODES {
        let (mut state, rx) = make_state();
        assert_eq!(
            feed_and_collect(&mut state, &rx, mode.query),
            mode.default_reply,
            "{}",
            mode.label
        );
    }
}

#[test]
fn alt_escape_modes_report_set_and_reset_truthfully() {
    for mode in &ALT_ESCAPE_MODES {
        let label = mode.label;
        let (mut state, rx) = make_state();

        let _ = feed_and_collect(&mut state, &rx, mode.set);
        assert_eq!(
            feed_and_collect(&mut state, &rx, mode.query),
            format!("\x1b[{label};1$y"),
            "{label} after set"
        );

        let _ = feed_and_collect(&mut state, &rx, mode.reset);
        assert_eq!(
            feed_and_collect(&mut state, &rx, mode.query),
            format!("\x1b[{label};2$y"),
            "{label} after reset"
        );
    }
}

#[test]
fn alt_escape_modes_return_to_their_defaults_on_ris_and_decstr() {
    for reset_sequence in [&b"\x1bc"[..], &b"\x1b[!p"[..]] {
        for mode in &ALT_ESCAPE_MODES {
            let label = mode.label;
            let (mut state, rx) = make_state();

            let _ = feed_and_collect(&mut state, &rx, mode.away);
            assert_eq!(
                feed_and_collect(&mut state, &rx, mode.query),
                mode.away_reply,
                "{label} moved off its default"
            );

            let _ = feed_and_collect(&mut state, &rx, reset_sequence);
            assert_eq!(
                feed_and_collect(&mut state, &rx, mode.query),
                mode.default_reply,
                "{label} after {reset_sequence:?}"
            );
        }
    }
}

#[test]
fn alt_escape_modes_decrqm_in_8bit_mode_uses_0x9b() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b G"); // S8C1T
    for (number, expected) in [
        ("1036", &b"\x9b?1036;1$y"[..]),
        ("1039", &b"\x9b?1039;2$y"[..]),
    ] {
        let query = format!("\x1b[?{number}$p");
        let resp = feed_and_collect_bytes(&mut state, &rx, query.as_bytes());
        assert_eq!(resp, expected, "?{number}");
    }
}
