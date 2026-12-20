// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What the clipboard sequences write to the log: `OSC 5522` (every packet
//! type, every consent outcome, a paste event and its one-time password) and
//! `OSC 52`.
//!
//! Terminal output is untrusted, and a log line is read by someone who never
//! saw the program's output. A line may carry a packet type, a count, a length
//! or a status, and nothing a program chose: not the data, not a MIME name,
//! not `pw`, not `name`. Every path runs through the real parser and
//! `TerminalState` with distinctive markers in all four, and no log line at
//! any level, trace included, may hold a marker in any spelling.

use std::sync::Arc;

use freminal_common::base64::{decode, encode};
use freminal_common::buffer_states::consent::{ConsentAnswer, ConsentDecision, ConsentId};
use freminal_common::buffer_states::kitty_clipboard::{ClipboardLocation, RequestTag};
use freminal_common::buffer_states::window_manipulation::WindowManipulation;
use freminal_common::config::KittyClipboardReadPolicy;
use freminal_common::host_capabilities::{
    ClipboardMimeSupport, ClipboardRead, HostCapabilities, KittyClipboardSupport, PrimarySelection,
};
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::io::{
    GuiReply, KittyClipboardReadOutcome, KittyClipboardStatus, KittyMimeListing,
};
use freminal_terminal_emulator::log_capture::{Captured, capture};
use freminal_terminal_emulator::state::internal::TerminalState;

const DATA: &str = "MARKERDATA";
const MIME: &str = "x-marker/type";
const PW: &str = "MARKERPW";
const NAME: &str = "MARKERNAME";

const ASKING: KittyClipboardSupport = KittyClipboardSupport {
    primary: PrimarySelection::Available,
    mime: ClipboardMimeSupport::AnyMime,
    read_policy: KittyClipboardReadPolicy::Ask,
};

/// Every spelling of `marker` a log might use: the text, its base64 (padded
/// and not), the hex a dump prints, and the decimal list a `{:?}` of bytes
/// prints.
fn spellings(marker: &str) -> Vec<String> {
    let base64 = encode(marker.as_bytes());
    let hex = marker
        .bytes()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ");
    let decimal = marker
        .bytes()
        .map(|b| b.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    vec![
        marker.to_owned(),
        base64.trim_end_matches('=').to_owned(),
        base64,
        hex,
        decimal,
    ]
}

fn forbidden() -> Vec<String> {
    [DATA, MIME, PW, NAME, "x-marker", "MARKER"]
        .into_iter()
        .flat_map(spellings)
        .collect()
}

fn assert_payload_free(context: &str, logs: &[Captured]) {
    assert_free_of(context, logs, &forbidden());
}

/// The password a paste event issued, as the program receives it: base64 in
/// the first packet's `pw` item. Returns the encoded text and the bytes.
fn issued_password(out: &[u8]) -> (String, Vec<u8>) {
    let text = String::from_utf8_lossy(out);
    let Some((_, after)) = text.split_once(":pw=") else {
        panic!("a paste event carries a password: {text:?}");
    };
    let encoded = after
        .split([';', '\x1b'])
        .next()
        .unwrap_or_default()
        .to_owned();
    let Ok(raw) = decode(encoded.as_bytes()) else {
        panic!("the password is base64: {encoded:?}");
    };
    (encoded, raw)
}

/// Every spelling a log might use for a password: its encoded text, with and
/// without padding, and its decoded bytes in hex and as a decimal list.
fn password_spellings(encoded: &str, raw: &[u8]) -> Vec<String> {
    let hex = raw
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ");
    let decimal = raw.iter().map(u8::to_string).collect::<Vec<_>>().join(", ");
    vec![
        encoded.to_owned(),
        encoded.trim_end_matches('=').to_owned(),
        hex,
        decimal,
    ]
}

fn assert_free_of(context: &str, logs: &[Captured], needles: &[String]) {
    assert!(!logs.is_empty(), "{context}: nothing was captured");
    for (level, message) in logs {
        for needle in needles {
            assert!(
                !message.contains(needle.as_str()),
                "{context}: {level} log holds {needle:?}: {message}"
            );
        }
    }
}

struct Rig {
    state: TerminalState,
    rx: crossbeam_channel::Receiver<PtyWrite>,
}

impl Rig {
    fn new(kitty_clipboard: KittyClipboardSupport, clipboard_read: ClipboardRead) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut state = TerminalState::new(tx, None);
        state.handler.set_host_capabilities(HostCapabilities {
            kitty_clipboard,
            clipboard_read,
            ..HostCapabilities::default()
        });
        Self { state, rx }
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.state.handle_incoming_data(bytes);
    }

    /// Every byte written to the PTY since the last call.
    fn pty_out(&self) -> Vec<u8> {
        let mut out = Vec::new();
        while let Ok(message) = self.rx.try_recv() {
            if let PtyWrite::Write(bytes) = message {
                out.extend_from_slice(&bytes);
            }
        }
        out
    }

    /// The consent requests queued so far, taking every window command.
    fn consents(&mut self) -> Vec<ConsentId> {
        std::mem::take(&mut self.state.window_commands)
            .into_iter()
            .filter_map(|command| match command {
                WindowManipulation::RequestConsent { id, .. } => Some(id),
                _ => None,
            })
            .collect()
    }
}

fn osc5522(body: &str) -> Vec<u8> {
    format!("\x1b]5522;{body}\x1b\\").into_bytes()
}

fn mime_b64() -> String {
    encode(MIME.as_bytes())
}

fn credentials() -> String {
    format!(
        ":name={}:pw={}",
        encode(NAME.as_bytes()),
        encode(PW.as_bytes())
    )
}

fn read_of(meta: &str, names: &[&str]) -> Vec<u8> {
    osc5522(&format!(
        "type=read{meta};{}",
        encode(names.join(" ").as_bytes())
    ))
}

fn data_reply(id: &str) -> GuiReply {
    GuiReply::KittyClipboardData {
        tag: RequestTag::sanitise(id.as_bytes()),
        outcome: KittyClipboardReadOutcome::Types(vec![(
            MIME.to_owned(),
            Arc::from(DATA.as_bytes()),
        )]),
    }
}

fn listing_reply(id: &str) -> GuiReply {
    GuiReply::KittyClipboardData {
        tag: RequestTag::sanitise(id.as_bytes()),
        outcome: KittyClipboardReadOutcome::List(vec![MIME.to_owned(), "text/plain".to_owned()]),
    }
}

/// Everything a trace-level capture of `run` holds, with a fresh invalid
/// sequence after it so the parser's own diagnostics run too.
fn logs_of(rig: &mut Rig, run: impl FnOnce(&mut Rig)) -> Vec<Captured> {
    let mut logs = capture(|| run(rig));
    logs.extend(capture(|| rig.feed(b"\x1b[99999999999999999999m")));
    logs
}

#[test]
fn a_write_logs_none_of_its_data_names_or_types() {
    let mut rig = Rig::new(ASKING, ClipboardRead::Denied);
    let logs = logs_of(&mut rig, |rig| {
        rig.feed(&osc5522(&format!("type=write:id=w1{}", credentials())));
        rig.feed(&osc5522(&format!(
            "type=wdata:mime={};{}",
            mime_b64(),
            encode(DATA.as_bytes())
        )));
        rig.feed(&osc5522(&format!(
            "type=walias:mime={};{}",
            mime_b64(),
            encode(b"x-marker/alias")
        )));
        rig.feed(&osc5522("type=wdata"));
        rig.state
            .handler
            .handle_gui_reply(&GuiReply::KittyClipboardWrite {
                tag: RequestTag::sanitise(b"w1"),
                status: KittyClipboardStatus::Done,
            });
    });
    assert!(
        logs.iter()
            .any(|(_, message)| message.contains("OSC 5522 write complete")),
        "the write path ran: {logs:?}"
    );
    assert_payload_free("write", &logs);
}

#[test]
fn damaged_and_refused_write_packets_log_none_of_what_they_carry() {
    let mut rig = Rig::new(ASKING, ClipboardRead::Denied);
    let logs = logs_of(&mut rig, |rig| {
        // Bad base64 in the data, in the type, and in the credentials.
        rig.feed(&osc5522("type=write"));
        rig.feed(&osc5522(&format!(
            "type=wdata:mime={};!!MARKERDATA",
            mime_b64()
        )));
        rig.feed(&osc5522("type=write"));
        rig.feed(&osc5522("type=wdata:mime=!!x-marker;AAAA"));
        rig.feed(&osc5522("type=write:pw=!!MARKERPW:name=!!MARKERNAME"));
        // A type no clipboard can name, and a data packet with no type.
        rig.feed(&osc5522("type=write"));
        rig.feed(&osc5522(&format!(
            "type=wdata:mime={};{}",
            encode(b"x marker/with space"),
            encode(DATA.as_bytes())
        )));
        rig.feed(&osc5522(&format!("type=wdata;{}", encode(DATA.as_bytes()))));
        // A bare metadata item, an unknown type, and too many keys.
        rig.feed(&osc5522("type=write:MARKERNAME"));
        rig.feed(&osc5522(&format!("type=MARKERDATA:mime={}", mime_b64())));
        let keys: String = ":k=MARKERDATA".repeat(80);
        rig.feed(&osc5522(&format!("type=write{keys}")));
        // A write with an alias whose target never got data.
        rig.feed(&osc5522("type=write"));
        rig.feed(&osc5522(&format!(
            "type=walias:mime={};{}",
            mime_b64(),
            encode(b"x-marker/alias")
        )));
        rig.feed(&osc5522("type=wdata"));
    });
    assert_payload_free("damaged write", &logs);
}

#[test]
fn a_read_logs_none_of_its_names_credentials_or_data_through_every_consent_outcome() {
    let mut rig = Rig::new(ASKING, ClipboardRead::Denied);
    let logs = logs_of(&mut rig, |rig| {
        // Allowed once, then answered with data.
        rig.feed(&read_of(&format!(":id=r1{}", credentials()), &[MIME]));
        for id in rig.consents() {
            let _ = rig
                .state
                .deliver_consent(id, ConsentAnswer::Decided(ConsentDecision::Allowed));
        }
        rig.state.window_commands.clear();
        rig.state.handler.handle_gui_reply(&data_reply("r1"));

        // Allowed for the session, then served from the allow-list.
        rig.feed(&read_of(&format!(":id=r2{}", credentials()), &[MIME]));
        for id in rig.consents() {
            let _ = rig.state.deliver_consent(
                id,
                ConsentAnswer::Decided(ConsentDecision::AllowedForSession),
            );
        }
        rig.state.window_commands.clear();
        rig.state.handler.handle_gui_reply(&data_reply("r2"));
        rig.feed(&read_of(&format!(":id=r3{}", credentials()), &[MIME]));
        rig.state.window_commands.clear();
        rig.state.handler.handle_gui_reply(&data_reply("r3"));

        // Denied.
        rig.feed(&read_of(
            &format!(":id=r4:name={}", encode(NAME.as_bytes())),
            &[MIME],
        ));
        for id in rig.consents() {
            let _ = rig
                .state
                .deliver_consent(id, ConsentAnswer::Decided(ConsentDecision::Denied));
        }

        // A second read while one is in flight, and one whose names are unusable.
        rig.feed(&read_of(":id=r5", &[MIME]));
        rig.feed(&read_of(":id=r6", &[MIME]));
        rig.feed(&read_of(":id=r7", &["x marker"]));
        rig.feed(&osc5522("type=read;!!MARKERDATA"));
        rig.feed(&osc5522("type=read:MARKERNAME;AAAA"));
        rig.feed(&osc5522(&format!(
            "type=read:pw=!!MARKERPW;{}",
            encode(b".")
        )));

        // A GUI answer nobody is waiting for, an error, and a bad listing.
        rig.state.handler.handle_gui_reply(&data_reply("ghost"));
        rig.state
            .handler
            .handle_gui_reply(&GuiReply::KittyClipboardData {
                tag: None,
                outcome: KittyClipboardReadOutcome::Error(KittyClipboardStatus::Eio),
            });
    });
    assert!(
        logs.iter()
            .any(|(_, message)| message.contains("OSC 5522 read")),
        "the read path ran: {logs:?}"
    );
    assert_payload_free("read", &logs);
}

#[test]
fn a_read_refused_by_policy_and_a_listing_log_none_of_the_names() {
    let refusing = KittyClipboardSupport {
        read_policy: KittyClipboardReadPolicy::Off,
        ..ASKING
    };
    let mut rig = Rig::new(refusing, ClipboardRead::Denied);
    let logs = logs_of(&mut rig, |rig| {
        rig.feed(&read_of(&format!(":id=p1{}", credentials()), &[MIME]));
    });
    assert_payload_free("refused read", &logs);

    let mut rig = Rig::new(ASKING, ClipboardRead::Denied);
    let logs = logs_of(&mut rig, |rig| {
        rig.feed(&osc5522("type=read:id=l1;."));
        rig.state.window_commands.clear();
        rig.state.handler.handle_gui_reply(&listing_reply("l1"));
    });
    assert_payload_free("listing", &logs);
}

#[test]
fn a_paste_event_and_the_read_it_authorises_log_none_of_the_password_or_names() {
    let mut rig = Rig::new(ASKING, ClipboardRead::Denied);
    let mut issued = None;
    let logs = logs_of(&mut rig, |rig| {
        rig.feed(b"\x1b[?5522h");
        rig.state
            .handler
            .handle_gui_reply(&GuiReply::KittyPasteEvent {
                location: ClipboardLocation::Clipboard,
                listing: KittyMimeListing::new(vec![MIME.to_owned(), "text/plain".to_owned()]),
            });
        // The password the event actually issued authorises one read without
        // a prompt; a log that held it would let anyone reading the log do the
        // same.
        let (encoded, raw) = issued_password(&rig.pty_out());
        rig.feed(&read_of(
            &format!(":id=e0:name={}:pw={encoded}", encode(NAME.as_bytes())),
            &["text/plain"],
        ));
        assert!(
            rig.consents().is_empty(),
            "the issued password reads without a prompt"
        );
        issued = Some((encoded, raw));
        // A read with another password is refused or asked about.
        rig.feed(&read_of(
            &format!(
                ":id=e1:name={}:pw={}",
                encode(NAME.as_bytes()),
                encode(PW.as_bytes())
            ),
            &[MIME],
        ));
        for id in rig.consents() {
            let _ = rig
                .state
                .deliver_consent(id, ConsentAnswer::Decided(ConsentDecision::Denied));
        }
        rig.feed(b"\x1b[?5522l");
        rig.state
            .handler
            .handle_gui_reply(&GuiReply::KittyPasteEvent {
                location: ClipboardLocation::Clipboard,
                listing: KittyMimeListing::new(vec![MIME.to_owned()]),
            });
    });
    assert!(
        logs.iter()
            .any(|(_, message)| message.contains("kitty paste event")),
        "the paste event path ran: {logs:?}"
    );
    assert_payload_free("paste event", &logs);
    let Some((encoded, raw)) = issued else {
        panic!("the paste event issued a password");
    };
    assert_free_of(
        "paste event password",
        &logs,
        &password_spellings(&encoded, &raw),
    );
}

#[test]
fn osc52_writes_queries_and_binary_data_log_none_of_the_selection() {
    for clipboard_read in [ClipboardRead::Denied, ClipboardRead::Allowed] {
        let mut rig = Rig::new(ASKING, clipboard_read);
        let logs = logs_of(&mut rig, |rig| {
            let write = format!("\x1b]52;c;{}\x07", encode(DATA.as_bytes()));
            rig.feed(write.as_bytes());
            // A query, a query naming only unsupported selections, and no data.
            rig.feed(b"\x1b]52;c;?\x07");
            rig.feed(b"\x1b]52;MARKERNAME;?\x07");
            rig.feed(b"\x1b]52;c\x07");
            // Bad base64, and binary data holding the marker.
            rig.feed(b"\x1b]52;c;!!MARKERDATA\x07");
            let mut binary = b"\xff\xfe".to_vec();
            binary.extend_from_slice(DATA.as_bytes());
            let binary = format!("\x1b]52;c;{}\x07", encode(&binary));
            rig.feed(binary.as_bytes());
            // The same write inside a tmux wrapper, whose ESCs are doubled.
            let wrapped = format!(
                "\x1bPtmux;\x1b\x1b]52;c;{}\x07\x1b\\",
                encode(DATA.as_bytes())
            );
            rig.feed(wrapped.as_bytes());
        });
        assert_payload_free("OSC 52", &logs);
    }
}
