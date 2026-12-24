//! Fuzz the size caps on the parser's string states, without a huge input.
//!
//! The parser accumulates an APC, OSC or DCS body, or a run of CSI parameter
//! bytes, up to a fixed cap and drops anything longer. Reaching those caps
//! with ordinary fuzzing would take inputs of 64 KiB (CSI), 1 MiB (APC, OSC)
//! or 64 MiB (DCS, OSC 1337); `-max_len` rules that out. This target instead
//! decodes a short spec and expands it, feeding the repeated block to
//! `TerminalEmulator::handle_incoming_data` in 64 KiB pieces, so the harness
//! holds one piece and the emulator holds what its own caps allow.
//!
//! The input is decoded by `freminal_fuzz::string_caps::Spec::decode`, which
//! the unit tests that pin the committed seeds share with this target.
//!
//! Input layout (inputs shorter than five bytes are ignored):
//!
//! - byte 0 picks the introducer, modulo `KINDS.len()`, in `KINDS` index
//!   order: APC (kitty graphics, then other), OSC 2 (title), OSC 52
//!   (clipboard), OSC 1337 (iTerm2 file), DCS (sixel, tmux passthrough,
//!   other), CSI parameters, OSC 0 (title), OSC 66 (text sizing), OSC 5113
//!   (kitty file transfer), OSC 5522 (kitty clipboard) and OSC 21 (kitty
//!   colour control, appended last: a kind byte below 13 keeps its index, a
//!   larger byte of an older persistent-corpus input now maps to a different,
//!   still valid, kind because the modulus grew from 13 to 14);
//! - byte 1 picks the terminator: none (the string stays open), `ESC \`, BEL
//!   (an OSC terminator; ST for the other introducers) or CAN (abort);
//! - bytes 2 and 3 are a little-endian `u16` that sets the body length: below
//!   `0x8000` it spreads the length evenly from nothing up to the cap, and from
//!   `0x8000` it lands within 16 bytes either side of the cap, so both sides of
//!   every cap boundary are tried;
//! - byte 4 is the block length (`1 + byte % 64`), and the block is the next
//!   that many bytes (an empty block is `A`).
//!
//! The caps come from the parser (`MAX_APC_BYTES` and `MAX_OSC_BYTES` 1 MiB,
//! `MAX_OSC_CLIPBOARD_BYTES` about 1.4 MiB, `MAX_OSC_TEXT_SIZING_BYTES` about
//! 4 KiB, `MAX_OSC_COLOR_CONTROL_BYTES` 16 KiB, `MAX_OSC_LARGE_BYTES` and
//! `MAX_DCS_BYTES` 64 MiB, `MAX_CSI_BYTES` 64 KiB). The two 64 MiB caps are
//! **not** reached: in the instrumented fuzz build a 64 MiB feed takes 30 to
//! 95 seconds, past the 25 second per-input timeout. DCS and OSC 1337 strings
//! are fed at most `LARGE_CAP_FED` bytes instead, which still exercises their
//! accumulation, the sixel decoder, the tmux replay and the open-string state
//! at that size, and the cap assertions below use the real caps.
//!
//! Invariants asserted after every piece, on what a cap protects:
//!
//! - an open APC, DCS or CSI keeps at most its cap (plus one pending ESC) in
//!   the parser's accumulated sequence;
//! - a title reaches the window commands truncated to `MAX_TITLE_BYTES`;
//! - a clipboard write reaches them no larger than `MAX_OSC52_WRITE_BYTES`,
//!   as decoded bytes and as text after UTF-8 conversion;
//! - after an ST or BEL terminator the parser is back in the ground state,
//!   provided the block holds no ESC, CAN, SUB or C1 byte (`0x80..=0x9F`).
//!   Such a block can end the opened string early and leave another sequence
//!   open, which a later terminator need not close (an `ESC [ 1 2` block in an
//!   OSC leaves a CSI open, and BEL does not end a CSI), so the check would
//!   fail on correct behaviour.
//!
//! An OSC body is private to its parser, so OSC 2 and OSC 1337 caps are
//! checked only through the two invariants above (the title and clipboard
//! ones) and otherwise assert no panic, hang or out-of-memory.
//!
//! Hermetic: the host capabilities are left at their default, kitty graphics
//! file transmission refused, so a `t=f`, `t=t` or `t=s` command in a block
//! opens nothing, and no other path reachable from `handle_incoming_data`
//! touches the filesystem. The target needs no sandbox to be safe (it runs
//! inside the default one anyway).

#![no_main]

use freminal_common::buffer_states::window_manipulation::WindowManipulation;
use freminal_common::host_capabilities::{HostCapabilities, KittyFileTransmission};
use freminal_fuzz::string_caps::Spec;
use freminal_terminal_emulator::ansi::ParserInner;
use freminal_terminal_emulator::ansi_components::apc::MAX_APC_BYTES;
use freminal_terminal_emulator::ansi_components::csi::MAX_CSI_BYTES;
use freminal_terminal_emulator::ansi_components::dcs::MAX_DCS_BYTES;
use freminal_terminal_emulator::ansi_components::osc::MAX_TITLE_BYTES;
use freminal_terminal_emulator::ansi_components::osc_clipboard::MAX_OSC52_WRITE_BYTES;
use freminal_terminal_emulator::interface::TerminalEmulator;
use libfuzzer_sys::fuzz_target;

/// Check what the caps protect against the emulator's current state, then
/// clear the window commands so they cannot pile up.
fn check_and_drain(emulator: &mut TerminalEmulator) {
    let accumulated = match &emulator.internal.parser.inner {
        ParserInner::Apc(parser) => Some((parser.sequence.len(), MAX_APC_BYTES, "APC")),
        ParserInner::Dcs(parser) => Some((parser.sequence.len(), MAX_DCS_BYTES, "DCS")),
        ParserInner::Csi(parser) => Some((parser.sequence.len(), MAX_CSI_BYTES, "CSI")),
        _ => None,
    };
    if let Some((len, cap, name)) = accumulated {
        assert!(len <= cap + 1, "open {name} holds {len} bytes, cap {cap}");
    }
    for command in &emulator.internal.window_commands {
        match command {
            WindowManipulation::SetTitleBarText(title) | WindowManipulation::SetIconName(title) => {
                assert!(
                    title.len() <= MAX_TITLE_BYTES,
                    "title of {} bytes",
                    title.len()
                );
            }
            WindowManipulation::SetClipboard(_, content) => {
                assert!(
                    content.len() <= MAX_OSC52_WRITE_BYTES,
                    "clipboard write of {} bytes",
                    content.len()
                );
            }
            _ => {}
        }
    }
    emulator.internal.window_commands.clear();
}

fuzz_target!(|data: &[u8]| {
    let Some(spec) = Spec::decode(data) else {
        return;
    };
    let piece = spec.piece();

    let (mut emulator, write_rx) = TerminalEmulator::new_headless(None);
    emulator
        .internal
        .handler
        .set_host_capabilities(HostCapabilities {
            kitty_file_transmission: KittyFileTransmission::Refused,
            ..HostCapabilities::default()
        });
    if emulator.set_win_size(80, 24, 8, 16).is_err() {
        return;
    }

    emulator.handle_incoming_data(spec.kind.open);
    for take in spec.takes() {
        emulator.handle_incoming_data(piece.get(..take).unwrap_or(&piece));
        check_and_drain(&mut emulator);
        write_rx.try_iter().for_each(drop);
    }

    emulator.handle_incoming_data(spec.terminator_bytes());
    check_and_drain(&mut emulator);
    write_rx.try_iter().for_each(drop);

    let block_is_inert = !spec
        .block
        .iter()
        .any(|&byte| matches!(byte, 0x18 | 0x1a | 0x1b | 0x80..=0x9f));
    if spec.terminator.closes() && block_is_inert {
        assert!(
            matches!(emulator.internal.parser.inner, ParserInner::Empty),
            "parser still inside a string after its terminator"
        );
    }
});
