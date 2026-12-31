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

use freminal_common::buffer_states::consent::{ConsentAnswer, ConsentDecision};
use freminal_common::buffer_states::modes::s8c1t::S8c1t;
use freminal_common::buffer_states::osc_terminator::OscTerminator;
use freminal_common::buffer_states::window_manipulation::WindowManipulation;
use freminal_common::config::KittyClipboardReadPolicy;
use freminal_common::host_capabilities::{
    ClipboardMimeSupport, HostCapabilities, KittyClipboardSupport, PrimarySelection,
};
use freminal_common::pty_write::PtyWrite;
use freminal_fuzz::gui_reply::{Decoded, VARIANT_COUNT, decode, variant_index};
use freminal_fuzz::{check_osc_reply_terminator, check_reply_text};
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::io::GuiReply;
use libfuzzer_sys::fuzz_target;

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
    let Some(Decoded { variant, reply }) = decode(data) else {
        return;
    };
    assert_eq!(
        variant_index(&reply),
        variant % VARIANT_COUNT,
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
