//! Fuzz the serialiser for replies only the GUI thread can produce.
//!
//! Builds a `GuiReply` from the input (any variant, with arbitrary numbers and
//! strings) and writes it through `TerminalEmulator::write_gui_reply`, once
//! with S8C1T off (7-bit introducers) and once with it on (8-bit C1
//! introducers). The S8C1T mode is set through the handler's public
//! `set_s8c1t_mode`. Every reply written is checked with
//! `freminal_fuzz::check_reply_text`: it is one well-framed sequence
//! (introducer, body, string terminator), ESC and BEL appear only as that
//! framing, the body holds no C0 control or DEL and is valid UTF-8, it is not a
//! `DCS tmux;` envelope, a CSI reply is parameter bytes, then intermediate
//! bytes, then exactly one final byte that ends it, and the body holds no
//! Unicode control character, so no C1 code point survives the sanitisers. A
//! reply that fails the check would let an application inject input into
//! itself.
//!
//! Input layout: byte 0 picks the variant (modulo the variant count), bytes
//! 1 to 8 are two little-endian `u32` numbers (the `x`/`y` or `height`/`width`
//! fields; their parity also picks `WindowStateReport` and
//! `Osc99CloseTracking`), and the remainder is split at every `0xFF` byte
//! (never valid UTF-8, so it cannot occur inside a string) into the variant's
//! strings, converted lossily so any control character (C0, DEL, C1) can
//! appear. An `Option<String>` is `None` when its piece is missing and `Some`
//! otherwise; the live ids of `Osc99Alive` are all pieces after the first.
//! The listing of `KittyPasteEvent` is every piece (its location follows the
//! parity of `x`), and the target turns the paste-events mode on first, so the
//! three packets and their one-time password are written and checked. A
//! `KittyClipboardData` answer is written only to a read that is waiting for
//! it, so before each write of one the target starts a read of `text/plain`
//! and allows it, and the answer's `OK`, `DATA` and `DONE` packets are checked.
//! Inputs shorter than nine bytes are ignored.
//!
//! `Clipboard::base64_payload` is taken raw like every other string: the writer
//! validates it as strict base64 and answers with an empty payload when it is
//! not (`checked_clipboard_payload`), so it is under the same invariant.
//!
//! Invariant asserted: every reply passes `check_reply_text`, and the target
//! does not panic, hang or run out of memory. The target touches no files.

#![no_main]

use std::sync::Arc;

use freminal_common::buffer_states::consent::{ConsentAnswer, ConsentDecision};
use freminal_common::buffer_states::kitty_clipboard::{ClipboardLocation, RequestTag};
use freminal_common::buffer_states::modes::s8c1t::S8c1t;
use freminal_common::buffer_states::osc_terminator::OscTerminator;
use freminal_common::buffer_states::window_manipulation::WindowManipulation;
use freminal_common::config::KittyClipboardReadPolicy;
use freminal_common::host_capabilities::{
    ClipboardMimeSupport, HostCapabilities, KittyClipboardSupport, PrimarySelection,
};
use freminal_common::pty_write::PtyWrite;
use freminal_fuzz::{check_osc_reply_terminator, check_reply_text};
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::io::{
    GuiReply, KittyClipboardReadOutcome, KittyClipboardStatus, KittyMimeListing,
    Osc99CloseTracking, WindowStateReport,
};
use libfuzzer_sys::fuzz_target;

/// How many `GuiReply` variants the first input byte chooses between: the
/// number of arms of [`variant_index`].
const VARIANT_COUNT: u8 = 13;

/// The index `build_reply` gives each variant. The match has no wildcard, so a
/// new `GuiReply` variant stops this target compiling until it is given an
/// index here and an arm in `build_reply`, and `VARIANT_COUNT` is raised.
const fn variant_index(reply: &GuiReply) -> u8 {
    match reply {
        GuiReply::WindowState(_) => 0,
        GuiReply::WindowPosition { .. } => 1,
        GuiReply::WindowSizePixels { .. } => 2,
        GuiReply::ScreenSizePixels { .. } => 3,
        GuiReply::IconLabel(_) => 4,
        GuiReply::WindowTitle(_) => 5,
        GuiReply::Clipboard { .. } => 6,
        GuiReply::Osc99Activation { .. } => 7,
        GuiReply::Osc99Closed { .. } => 8,
        GuiReply::Osc99Alive { .. } => 9,
        GuiReply::KittyClipboardWrite { .. } => 10,
        GuiReply::KittyClipboardData { .. } => 11,
        GuiReply::KittyPasteEvent { .. } => 12,
    }
}

/// The byte that separates string pieces; never valid in UTF-8.
const PIECE_SEPARATOR: u8 = 0xFF;

/// A little-endian `u32` as a `usize`.
fn number(bytes: [u8; 4]) -> usize {
    usize::try_from(u32::from_le_bytes(bytes)).unwrap_or(usize::MAX)
}

/// Build the reply the input describes.
fn build_reply(variant: u8, x: usize, y: usize, pieces: &[&[u8]]) -> GuiReply {
    let text = |index: usize| -> String {
        String::from_utf8_lossy(pieces.get(index).copied().unwrap_or_default()).into_owned()
    };
    let optional = |index: usize| pieces.get(index).map(|_| text(index));
    match variant % VARIANT_COUNT {
        0 => GuiReply::WindowState(if x % 2 == 0 {
            WindowStateReport::Normal
        } else {
            WindowStateReport::Iconified
        }),
        1 => GuiReply::WindowPosition { x, y },
        2 => GuiReply::WindowSizePixels {
            height: x,
            width: y,
        },
        3 => GuiReply::ScreenSizePixels {
            height: x,
            width: y,
        },
        4 => GuiReply::IconLabel(text(0)),
        5 => GuiReply::WindowTitle(text(0)),
        6 => GuiReply::Clipboard {
            selection: text(0).into(),
            base64_payload: text(1),
            terminator: if x % 2 == 0 {
                OscTerminator::Bel
            } else {
                OscTerminator::St
            },
        },
        7 => GuiReply::Osc99Activation {
            id: optional(0),
            button: optional(1),
        },
        8 => GuiReply::Osc99Closed {
            id: optional(0),
            tracking: if x % 2 == 0 {
                Osc99CloseTracking::Tracked
            } else {
                Osc99CloseTracking::Untracked
            },
        },
        9 => GuiReply::Osc99Alive {
            request_id: optional(0),
            live_ids: (1..pieces.len()).map(text).collect(),
        },
        10 => GuiReply::KittyClipboardWrite {
            tag: pieces.first().and_then(|piece| RequestTag::sanitise(piece)),
            status: [
                KittyClipboardStatus::Done,
                KittyClipboardStatus::Einval,
                KittyClipboardStatus::Enosys,
                KittyClipboardStatus::Eperm,
                KittyClipboardStatus::Eio,
                KittyClipboardStatus::Efbig,
                KittyClipboardStatus::Ebusy,
            ][x % 7],
        },
        11 => GuiReply::KittyClipboardData {
            tag: pieces.first().and_then(|piece| RequestTag::sanitise(piece)),
            outcome: match x % 3 {
                0 => KittyClipboardReadOutcome::Types(
                    (1..pieces.len())
                        .map(|index| {
                            let bytes: &[u8] = pieces.get(index).copied().unwrap_or_default();
                            (text(index), Arc::from(bytes))
                        })
                        .collect(),
                ),
                1 => KittyClipboardReadOutcome::List((1..pieces.len()).map(text).collect()),
                _ => KittyClipboardReadOutcome::Error(KittyClipboardStatus::Enosys),
            },
        },
        _ => GuiReply::KittyPasteEvent {
            location: if x % 2 == 0 {
                ClipboardLocation::Clipboard
            } else {
                ClipboardLocation::Primary
            },
            listing: KittyMimeListing::new((0..pieces.len()).map(text).collect()),
        },
    }
}

/// The terminator `reply`'s OSC sequence must end with: the one an OSC 52
/// answer carries from its query, and ST for the reports that answer no query.
/// `None` for the replies that are not a single OSC sequence.
const fn expected_terminator(reply: &GuiReply) -> Option<OscTerminator> {
    match reply {
        GuiReply::Clipboard { terminator, .. } => Some(*terminator),
        GuiReply::IconLabel(_)
        | GuiReply::WindowTitle(_)
        | GuiReply::Osc99Activation { .. }
        | GuiReply::Osc99Closed { .. }
        | GuiReply::Osc99Alive { .. } => Some(OscTerminator::St),
        // Every other variant is listed, so a new variant must be classified
        // here to compile. CSI reports are no OSC; the kitty clipboard replies
        // are streams of several packets, checked by their own oracle.
        GuiReply::WindowState(_)
        | GuiReply::WindowPosition { .. }
        | GuiReply::WindowSizePixels { .. }
        | GuiReply::ScreenSizePixels { .. }
        | GuiReply::KittyClipboardWrite { .. }
        | GuiReply::KittyClipboardData { .. }
        | GuiReply::KittyPasteEvent { .. } => None,
    }
}

/// The base64 of `text/plain`, the one type the armed read asks for.
const READ_OF_TEXT: &[u8] = b"\x1b]5522;type=read:id=fuzz;dGV4dC9wbGFpbg==\x1b\\";

/// Put the emulator's kitty clipboard read in the state where it waits for the
/// GUI's answer: a read of `text/plain` that the user has allowed. Without it
/// a `KittyClipboardData` reply is ignored and nothing is written to check.
fn arm_read(emulator: &mut TerminalEmulator) {
    emulator
        .internal
        .handler
        .set_host_capabilities(HostCapabilities {
            kitty_clipboard: KittyClipboardSupport {
                primary: PrimarySelection::Available,
                mime: ClipboardMimeSupport::AnyMime,
                read_policy: KittyClipboardReadPolicy::Ask,
            },
            ..HostCapabilities::default()
        });
    emulator.internal.handle_incoming_data(READ_OF_TEXT);
    let commands = std::mem::take(&mut emulator.internal.window_commands);
    for command in commands {
        if let WindowManipulation::RequestConsent { id, .. } = command {
            let _receipt = emulator
                .internal
                .deliver_consent(id, ConsentAnswer::Decided(ConsentDecision::Allowed));
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let [variant, x0, x1, x2, x3, y0, y1, y2, y3, strings @ ..] = data else {
        return;
    };
    let x = number([*x0, *x1, *x2, *x3]);
    let y = number([*y0, *y1, *y2, *y3]);
    let pieces: Vec<&[u8]> = strings.split(|&b| b == PIECE_SEPARATOR).collect();
    let reply = build_reply(*variant, x, y, &pieces);
    assert_eq!(
        variant_index(&reply),
        *variant % VARIANT_COUNT,
        "build_reply built a different variant than the input selected"
    );

    let (mut emulator, write_rx) = TerminalEmulator::new_headless(None);
    // A paste event is written only while the program has the mode on.
    emulator.handle_incoming_data(b"\x1b[?5522h");
    for mode in [S8c1t::SevenBit, S8c1t::EightBit] {
        emulator.internal.handler.set_s8c1t_mode(mode);
        if matches!(reply, GuiReply::KittyClipboardData { .. }) {
            arm_read(&mut emulator);
            // Drain what arming wrote; only the answer's packets are checked.
            while write_rx.try_recv().is_ok() {}
        }
        emulator.write_gui_reply(&reply);
        for write in write_rx.try_iter() {
            if let PtyWrite::Write(bytes) = write {
                assert_eq!(
                    check_reply_text(&bytes),
                    Ok(()),
                    "{mode:?} reply to {reply:?} violates the reply rules: {bytes:?}"
                );
                if let Some(expected) = expected_terminator(&reply) {
                    assert_eq!(
                        check_osc_reply_terminator(&bytes, expected),
                        Ok(()),
                        "{mode:?} reply to {reply:?} must end with {expected:?}: {bytes:?}"
                    );
                }
            }
        }
    }
});
