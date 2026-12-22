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
//! Input layout (inputs shorter than five bytes are ignored):
//!
//! - byte 0 picks the introducer, modulo `KINDS.len()`: APC (kitty graphics
//!   and other), OSC 2 (title), OSC 52 (clipboard), OSC 66 (text sizing),
//!   OSC 1337 (iTerm2 file), OSC 5113 (kitty file transfer), OSC 5522 (kitty
//!   clipboard), OSC 21 (kitty colour control, appended last so the earlier
//!   kinds keep their index), DCS (sixel, tmux passthrough, other) and CSI
//!   parameters;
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
use freminal_terminal_emulator::ansi::ParserInner;
use freminal_terminal_emulator::ansi_components::apc::MAX_APC_BYTES;
use freminal_terminal_emulator::ansi_components::csi::MAX_CSI_BYTES;
use freminal_terminal_emulator::ansi_components::dcs::MAX_DCS_BYTES;
use freminal_terminal_emulator::ansi_components::osc::{
    MAX_OSC_BYTES, MAX_OSC_CLIPBOARD_BYTES, MAX_OSC_COLOR_CONTROL_BYTES,
    MAX_OSC_FILE_TRANSFER_BYTES, MAX_OSC_KITTY_CLIPBOARD_BYTES, MAX_OSC_LARGE_BYTES,
    MAX_OSC_TEXT_SIZING_BYTES, MAX_TITLE_BYTES,
};
use freminal_terminal_emulator::ansi_components::osc_clipboard::MAX_OSC52_WRITE_BYTES;
use freminal_terminal_emulator::interface::TerminalEmulator;
use libfuzzer_sys::fuzz_target;

/// Bytes fed to the emulator per call, and the size of the one piece built.
const PIECE_LEN: usize = 64 * 1024;

/// The most body bytes fed for an introducer whose real cap is far above the
/// others (the two 64 MiB caps). Parsing is linear, but in the instrumented
/// fuzz build a byte costs on the order of 20,000 instructions through the
/// emulator (about 20 G for 1 MiB of ESC-dense body, a few seconds), so a
/// 64 MiB feed would run far past the per-input timeout.
const LARGE_CAP_FED: usize = 1024 * 1024;

/// A body length at or above this value of the length field lands near the cap.
const NEAR_CAP_FROM: u16 = 0x8000;

/// How far either side of the cap a near-cap length may fall, in bytes.
const NEAR_CAP_SPAN: usize = 16;

/// What opens a string and which cap bounds it.
struct Kind {
    /// The bytes that open the string, counted in the body length.
    open: &'static [u8],
    /// The cap on the accumulated body, in bytes.
    cap: usize,
}

/// The introducers a spec can pick.
const KINDS: [Kind; 14] = [
    Kind {
        open: b"\x1b_G",
        cap: MAX_APC_BYTES,
    },
    Kind {
        open: b"\x1b_X",
        cap: MAX_APC_BYTES,
    },
    Kind {
        open: b"\x1b]2;",
        cap: MAX_OSC_BYTES,
    },
    Kind {
        open: b"\x1b]52;c;",
        cap: MAX_OSC_CLIPBOARD_BYTES,
    },
    Kind {
        open: b"\x1b]1337;File=inline=1:",
        cap: MAX_OSC_LARGE_BYTES,
    },
    Kind {
        open: b"\x1bPq",
        cap: MAX_DCS_BYTES,
    },
    Kind {
        open: b"\x1bPtmux;",
        cap: MAX_DCS_BYTES,
    },
    Kind {
        open: b"\x1bP1;1|",
        cap: MAX_DCS_BYTES,
    },
    Kind {
        open: b"\x1b[",
        cap: MAX_CSI_BYTES,
    },
    Kind {
        open: b"\x1b]0;",
        cap: MAX_OSC_BYTES,
    },
    Kind {
        open: b"\x1b]66;s=2;",
        cap: MAX_OSC_TEXT_SIZING_BYTES,
    },
    Kind {
        open: b"\x1b]5113;",
        cap: MAX_OSC_FILE_TRANSFER_BYTES,
    },
    Kind {
        open: b"\x1b]5522;",
        cap: MAX_OSC_KITTY_CLIPBOARD_BYTES,
    },
    Kind {
        open: b"\x1b]21;",
        cap: MAX_OSC_COLOR_CONTROL_BYTES,
    },
];

/// How the string ends.
#[derive(Clone, Copy)]
enum Terminator {
    /// Nothing: the string stays open.
    None,
    /// `ESC \`.
    St,
    /// BEL for an OSC, `ESC \` for everything else.
    Bel,
    /// CAN, which aborts the string.
    Can,
}

impl Terminator {
    const fn from_byte(byte: u8) -> Self {
        match byte % 4 {
            0 => Self::None,
            1 => Self::St,
            2 => Self::Bel,
            _ => Self::Can,
        }
    }

    /// The bytes to feed, given whether the introducer is an OSC.
    const fn bytes(self, is_osc: bool) -> &'static [u8] {
        match self {
            Self::None => b"",
            Self::Bel if is_osc => b"\x07",
            Self::St | Self::Bel => b"\x1b\\",
            Self::Can => b"\x18",
        }
    }

    /// Whether the string is closed normally, so the parser must be idle.
    const fn closes(self) -> bool {
        matches!(self, Self::St | Self::Bel)
    }
}

/// The body length (opener included) a length field selects for `cap`.
///
/// Below `NEAR_CAP_FROM` the length is `cap * field / NEAR_CAP_FROM`, so the
/// field spreads it evenly from nothing up to just under the cap. The product
/// is formed before the division, otherwise a cap smaller than `NEAR_CAP_FROM`
/// (the 16 KiB and 4 KiB OSC caps) would round the factor to zero and every
/// such field would feed only the opener. A field at or above `NEAR_CAP_FROM`
/// lands within `NEAR_CAP_SPAN` bytes either side of the cap.
fn body_len(field: u16, cap: usize) -> usize {
    if field < NEAR_CAP_FROM {
        cap.saturating_mul(usize::from(field)) / usize::from(NEAR_CAP_FROM)
    } else {
        let offset = usize::from(field - NEAR_CAP_FROM) % (2 * NEAR_CAP_SPAN + 1);
        (cap + offset).saturating_sub(NEAR_CAP_SPAN)
    }
}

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
    let [kind, terminator, len_lo, len_hi, block_len, rest @ ..] = data else {
        return;
    };
    let Some(kind) = KINDS.get(usize::from(*kind) % KINDS.len()) else {
        return;
    };
    let terminator = Terminator::from_byte(*terminator);
    let fed_cap = if kind.cap > MAX_OSC_CLIPBOARD_BYTES {
        LARGE_CAP_FED
    } else {
        kind.cap
    };
    let wanted = body_len(u16::from_le_bytes([*len_lo, *len_hi]), fed_cap);
    let block_len = 1 + usize::from(*block_len) % 64;
    let block: &[u8] = rest.get(..block_len).unwrap_or(rest);
    let block: &[u8] = if block.is_empty() { b"A" } else { block };

    let piece: Vec<u8> = block.iter().copied().cycle().take(PIECE_LEN).collect();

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

    emulator.handle_incoming_data(kind.open);
    let mut remaining = wanted.saturating_sub(kind.open.len());
    while remaining > 0 {
        let take = remaining.min(PIECE_LEN);
        emulator.handle_incoming_data(piece.get(..take).unwrap_or(&piece));
        remaining -= take;
        check_and_drain(&mut emulator);
        write_rx.try_iter().for_each(drop);
    }

    let is_osc = kind.open.starts_with(b"\x1b]");
    emulator.handle_incoming_data(terminator.bytes(is_osc));
    check_and_drain(&mut emulator);
    write_rx.try_iter().for_each(drop);

    let block_is_inert = !block
        .iter()
        .any(|&byte| matches!(byte, 0x18 | 0x1a | 0x1b | 0x80..=0x9f));
    if terminator.closes() && block_is_inert {
        assert!(
            matches!(emulator.internal.parser.inner, ParserInner::Empty),
            "parser still inside a string after its terminator"
        );
    }
});
