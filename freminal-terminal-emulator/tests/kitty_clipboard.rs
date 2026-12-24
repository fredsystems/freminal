// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! End-to-end tests for the write half of the kitty clipboard protocol
//! (`OSC 5522`), through the real parser and `TerminalState`.
//!
//! The handler collects a write and, on its end packet, queues a
//! `SetClipboardContent` window command; the GUI applies it and answers with a
//! `GuiReply`. Errors the terminal itself can see are written to the PTY at
//! once. The expected bytes are literal on purpose: a helper that built them
//! would repeat the production logic and could not catch a regression in it.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crossbeam_channel::Receiver;
use freminal_common::base64::{decode, encode};
use freminal_common::buffer_states::consent::{
    ClipboardLocation as ConsentLocation, ClipboardOperation, ConsentAnswer, ConsentDecision,
    ConsentId, ConsentNotAsked, ConsentProtocol, SessionChoice,
};
use freminal_common::buffer_states::kitty_clipboard::{ClipboardLocation, RequestTag};
use freminal_common::buffer_states::window_manipulation::{
    KittyClipboardReadRequest, WindowManipulation,
};
use freminal_common::config::KittyClipboardReadPolicy;
use freminal_common::host_capabilities::{
    ClipboardMimeSupport, HostCapabilities, KittyClipboardSupport, PrimarySelection,
};
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::io::{
    GuiReply, KittyClipboardReadOutcome, KittyClipboardStatus, KittyMimeListing,
};
use freminal_terminal_emulator::state::internal::TerminalState;
use freminal_terminal_emulator::terminal_handler::{
    ConsentReceipt, KITTY_CLIPBOARD_DATA_CHUNK_BYTES, MAX_KITTY_CLIPBOARD_READ_TYPES,
    MAX_KITTY_CLIPBOARD_WRITE_BYTES, MAX_KITTY_CLIPBOARD_WRITE_TYPES, MAX_PACED_BYTES_PER_PUMP,
    MAX_QUEUED_KITTY_CLIPBOARD_STATUSES, PacedProgress, PacedSource, PacedStart, PacedStep,
    ProtocolOwner, PumpTrigger, SessionKey,
};

/// A host whose clipboard carries any type and has PRIMARY.
const ANY_MIME_WITH_PRIMARY: KittyClipboardSupport = KittyClipboardSupport {
    primary: PrimarySelection::Available,
    mime: ClipboardMimeSupport::AnyMime,
    ..KittyClipboardSupport::CONSERVATIVE
};

struct Rig {
    state: TerminalState,
    rx: Receiver<PtyWrite>,
    /// The reply queue's byte count, once a test blocks the writer.
    queued: Option<Arc<AtomicUsize>>,
    /// What the count is held at: zero, or full while the writer is blocked.
    held: usize,
}

impl Rig {
    fn new(kitty_clipboard: KittyClipboardSupport) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut state = TerminalState::new(tx, None);
        state.handler.set_host_capabilities(HostCapabilities {
            kitty_clipboard,
            ..HostCapabilities::default()
        });
        Self {
            state,
            rx,
            queued: None,
            held: 0,
        }
    }

    /// Make the reply queue look full, so a paced stream finds no room and
    /// stays running until [`Self::unblock_writer`].
    fn block_writer(&mut self) {
        let queued = Arc::new(AtomicUsize::new(MAX_PACED_BYTES_PER_PUMP));
        self.state.handler.set_reply_budget(Arc::clone(&queued));
        self.queued = Some(queued);
        self.held = MAX_PACED_BYTES_PER_PUMP;
    }

    fn unblock_writer(&mut self) {
        self.held = 0;
        if let Some(queued) = &self.queued {
            queued.store(0, Ordering::SeqCst);
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.state.handle_incoming_data(bytes);
    }

    /// Every byte written to the PTY since the last call.
    fn out(&self) -> Vec<u8> {
        if let Some(queued) = &self.queued {
            queued.store(self.held, Ordering::SeqCst);
        }
        let mut buf = Vec::new();
        while let Ok(msg) = self.rx.try_recv() {
            if let PtyWrite::Write(bytes) = msg {
                buf.extend_from_slice(&bytes);
            }
        }
        buf
    }

    /// The `SetClipboardContent` commands queued since the last call.
    fn writes(&mut self) -> Vec<WindowManipulation> {
        std::mem::take(&mut self.state.window_commands)
            .into_iter()
            .filter(|c| matches!(c, WindowManipulation::SetClipboardContent { .. }))
            .collect()
    }
}

/// No write command at all.
const fn no_writes() -> Vec<WindowManipulation> {
    Vec::new()
}

fn osc(body: &str) -> Vec<u8> {
    format!("\x1b]5522;{body}\x1b\\").into_bytes()
}

fn wdata(mime: &str, payload_b64: &str) -> Vec<u8> {
    osc(&format!(
        "type=wdata:mime={};{payload_b64}",
        encode(mime.as_bytes())
    ))
}

fn end() -> Vec<u8> {
    osc("type=wdata")
}

/// The reply a write error gets, 7-bit framed.
fn reply(status: &str) -> Vec<u8> {
    format!("\x1b]5522;type=write:status={status}\x1b\\").into_bytes()
}

fn reply_with_id(status: &str, id: &str) -> Vec<u8> {
    format!("\x1b]5522;type=write:status={status}:id={id}\x1b\\").into_bytes()
}

/// What one `SetClipboardContent` command carries.
struct WriteSeen {
    entries: Vec<(String, Vec<u8>)>,
    aliases: Vec<(String, String)>,
    location: ClipboardLocation,
    tag: Option<String>,
}

/// The only write command in `commands`.
fn single_write(commands: &[WindowManipulation]) -> WriteSeen {
    let [
        WindowManipulation::SetClipboardContent {
            tag,
            location,
            data,
        },
    ] = commands
    else {
        panic!("expected exactly one write, got {commands:?}");
    };
    WriteSeen {
        entries: data
            .entries()
            .iter()
            .map(|(mime, bytes)| (mime.clone(), bytes.clone()))
            .collect(),
        aliases: data.aliases().to_vec(),
        location: *location,
        tag: tag.as_ref().map(|t| t.as_str().to_owned()),
    }
}

fn text(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    vec![("text/plain".to_owned(), bytes.to_vec())]
}

// ── The write sequence ──────────────────────────────────────────────────────

#[test]
fn spec_write_sequence_queues_the_content_and_the_gui_answers_done() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write:id=abc"));
    rig.feed(&wdata("text/plain", &encode(b"hello")));
    rig.feed(&wdata("image/png", &encode(b"\x89PNG")));
    assert_eq!(
        rig.writes(),
        no_writes(),
        "nothing is queued before the end"
    );
    rig.feed(&end());

    let seen = single_write(&rig.writes());
    assert_eq!(
        seen.entries,
        vec![
            ("text/plain".to_owned(), b"hello".to_vec()),
            ("image/png".to_owned(), b"\x89PNG".to_vec()),
        ]
    );
    assert_eq!(seen.aliases, Vec::<(String, String)>::new());
    assert_eq!(seen.location, ClipboardLocation::Clipboard);
    assert_eq!(seen.tag.as_deref(), Some("abc"));
    assert_eq!(rig.out(), b"", "the answer comes from the GUI, not here");

    // The GUI's answer, once the clipboard took the data.
    rig.state
        .handler
        .handle_gui_reply(&GuiReply::KittyClipboardWrite {
            tag: RequestTag::sanitise(b"abc"),
            status: KittyClipboardStatus::Done,
        });
    assert_eq!(rig.out(), reply_with_id("DONE", "abc"));
}

#[test]
fn done_without_an_id_carries_no_id() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.state
        .handler
        .handle_gui_reply(&GuiReply::KittyClipboardWrite {
            tag: None,
            status: KittyClipboardStatus::Done,
        });
    assert_eq!(rig.out(), reply("DONE"));
}

#[test]
fn every_status_has_its_protocol_name() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    for (status, name) in [
        (KittyClipboardStatus::Done, "DONE"),
        (KittyClipboardStatus::Einval, "EINVAL"),
        (KittyClipboardStatus::Enosys, "ENOSYS"),
        (KittyClipboardStatus::Eperm, "EPERM"),
        (KittyClipboardStatus::Eio, "EIO"),
        (KittyClipboardStatus::Efbig, "EFBIG"),
        (KittyClipboardStatus::Ebusy, "EBUSY"),
    ] {
        rig.state
            .handler
            .handle_gui_reply(&GuiReply::KittyClipboardWrite { tag: None, status });
        assert_eq!(rig.out(), reply(name));
    }
}

#[test]
fn an_empty_write_is_still_handed_to_the_gui() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write"));
    rig.feed(&end());
    assert_eq!(
        single_write(&rig.writes()).entries,
        Vec::<(String, Vec<u8>)>::new()
    );
}

#[test]
fn a_type_with_an_empty_chunk_is_an_empty_entry_and_does_not_end_the_write() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write"));
    rig.feed(&wdata("text/plain", ""));
    assert_eq!(
        rig.writes(),
        no_writes(),
        "an empty chunk with a type is not the end"
    );
    rig.feed(&wdata("text/html", &encode(b"<b>")));
    rig.feed(&end());
    let entries = single_write(&rig.writes()).entries;
    assert_eq!(
        entries,
        vec![
            ("text/plain".to_owned(), Vec::new()),
            ("text/html".to_owned(), b"<b>".to_vec()),
        ]
    );
}

#[test]
fn packets_outside_a_write_do_nothing() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&wdata("text/plain", &encode(b"x")));
    rig.feed(&osc(&format!(
        "type=walias:mime={};{}",
        encode(b"text/plain"),
        encode(b"TEXT")
    )));
    rig.feed(&end());
    rig.feed(&osc("type=bogus"));
    assert_eq!(rig.writes(), no_writes());
    assert_eq!(rig.out(), b"");
}

// ── Chunking (CE4) ──────────────────────────────────────────────────────────

#[test]
fn a_payload_split_at_offsets_that_are_not_multiples_of_four_is_one_stream() {
    let data: Vec<u8> = (0..=255).collect();
    let encoded = encode(&data);
    for (first, second) in [(1, 5), (2, 7), (3, 11), (5, 6), (7, 100)] {
        let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
        rig.feed(&osc("type=write"));
        let (a, rest) = encoded.split_at(first);
        let (b, c) = rest.split_at(second.min(rest.len()));
        for part in [a, b, c] {
            rig.feed(&wdata("application/octet-stream", part));
        }
        rig.feed(&end());
        let entries = single_write(&rig.writes()).entries;
        assert_eq!(
            entries,
            vec![("application/octet-stream".to_owned(), data.clone())],
            "split at {first} and {second}"
        );
        assert_eq!(rig.out(), b"");
    }
}

#[test]
fn a_type_sent_again_after_another_continues_its_entry() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write"));
    rig.feed(&wdata("text/plain", &encode(b"ab")));
    rig.feed(&wdata("image/png", &encode(b"P")));
    rig.feed(&wdata("text/plain", &encode(b"cd")));
    rig.feed(&end());
    let entries = single_write(&rig.writes()).entries;
    assert_eq!(
        entries,
        vec![
            ("text/plain".to_owned(), b"abcd".to_vec()),
            ("image/png".to_owned(), b"P".to_vec()),
        ]
    );
}

#[test]
fn a_dangling_base64_character_at_the_end_of_a_type_is_einval() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write"));
    rig.feed(&wdata("text/plain", "QUJD" /* ABC */));
    rig.feed(&wdata("text/plain", "Q"));
    rig.feed(&end());
    assert_eq!(rig.writes(), no_writes());
    assert_eq!(rig.out(), reply("EINVAL"));
}

#[test]
fn an_unfinished_quantum_at_the_end_of_a_type_is_einval() {
    for payload in ["YQ", "YWI", "YQ="] {
        let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
        rig.feed(&osc("type=write"));
        rig.feed(&wdata("text/plain", payload));
        rig.feed(&end());
        assert_eq!(rig.writes(), no_writes(), "{payload}");
        assert_eq!(rig.out(), reply("EINVAL"), "{payload}");
    }
}

#[test]
fn data_after_a_closing_padding_is_einval() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write"));
    rig.feed(&wdata("text/plain", "YQ=="));
    rig.feed(&wdata("text/plain", "YWI="));
    rig.feed(&end());
    assert_eq!(rig.writes(), no_writes());
    assert_eq!(rig.out(), reply("EINVAL"));
}

#[test]
fn padding_split_across_packets_is_still_one_stream() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write"));
    rig.feed(&wdata("text/plain", "YQ"));
    rig.feed(&wdata("text/plain", "="));
    rig.feed(&wdata("text/plain", "="));
    rig.feed(&end());
    assert_eq!(single_write(&rig.writes()).entries, text(b"a"));
    assert_eq!(rig.out(), b"");
}

#[test]
fn an_unpadded_walias_payload_is_einval_and_a_padded_whitespace_list_is_taken() {
    let walias = |payload: &str| {
        osc(&format!(
            "type=walias:mime={};{payload}",
            encode(b"text/plain")
        ))
    };
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write"));
    rig.feed(&wdata("text/plain", &encode(b"x")));
    // "TEXT" is 4 bytes, so its base64 is padded; strip it.
    rig.feed(&walias(encode(b"TEXT").trim_end_matches('=')));
    rig.feed(&end());
    assert_eq!(rig.writes(), no_writes());
    assert_eq!(rig.out(), reply("EINVAL"));

    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write"));
    rig.feed(&wdata("text/plain", &encode(b"x")));
    rig.feed(&walias(&encode(b"TEXT\nSTRING\tUTF8_STRING")));
    rig.feed(&end());
    assert_eq!(
        single_write(&rig.writes()).aliases,
        vec![
            ("TEXT".to_owned(), "text/plain".to_owned()),
            ("STRING".to_owned(), "text/plain".to_owned()),
            ("UTF8_STRING".to_owned(), "text/plain".to_owned()),
        ]
    );
}

// ── Errors ──────────────────────────────────────────────────────────────────

#[test]
fn bad_base64_data_is_einval_and_the_rest_is_ignored_until_the_next_write() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write:id=w1"));
    rig.feed(&wdata("text/plain", "!!not base64!!"));
    assert_eq!(rig.out(), reply_with_id("EINVAL", "w1"));

    // The rest of that write is ignored: no reply, no command.
    rig.feed(&wdata("text/plain", &encode(b"later")));
    rig.feed(&end());
    assert_eq!(rig.writes(), no_writes());
    assert_eq!(rig.out(), b"");

    // The next `type=write` starts clean.
    rig.feed(&osc("type=write"));
    rig.feed(&wdata("text/plain", &encode(b"ok")));
    rig.feed(&end());
    let entries = single_write(&rig.writes()).entries;
    assert_eq!(entries, text(b"ok"));
}

#[test]
fn bad_base64_in_a_write_packets_own_keys_is_einval_with_its_id() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write:id=w2:name=!!!"));
    assert_eq!(rig.out(), reply_with_id("EINVAL", "w2"));
    rig.feed(&wdata("text/plain", &encode(b"x")));
    rig.feed(&end());
    assert_eq!(rig.writes(), no_writes());
    assert_eq!(rig.out(), b"");
}

#[test]
fn bad_base64_in_a_wdata_packets_mime_aborts_the_write() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write:id=w3"));
    rig.feed(&osc("type=wdata:mime=!!!;AAAA"));
    assert_eq!(rig.out(), reply_with_id("EINVAL", "w3"));
    rig.feed(&end());
    assert_eq!(rig.writes(), no_writes());
}

#[test]
fn data_with_no_mime_is_einval_but_an_empty_wdata_is_the_end() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write"));
    rig.feed(&osc("type=wdata;QUJD"));
    assert_eq!(rig.out(), reply("EINVAL"));
    rig.feed(&end());
    assert_eq!(
        rig.writes(),
        no_writes(),
        "the aborted write is not completed"
    );
}

#[test]
fn an_unusable_mime_type_is_einval() {
    for mime in ["", "has space", "ctl\u{1}"] {
        let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
        rig.feed(&osc("type=write"));
        rig.feed(&wdata(mime, "QUJD"));
        assert_eq!(rig.out(), reply("EINVAL"), "mime {mime:?}");
    }
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write"));
    rig.feed(&wdata(&"a".repeat(257), "QUJD"));
    assert_eq!(rig.out(), reply("EINVAL"), "a name one byte over the cap");
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write"));
    rig.feed(&wdata(&"a".repeat(256), "QUJD"));
    rig.feed(&end());
    assert_eq!(rig.writes().len(), 1, "a name at the cap is accepted");
}

/// One write of exactly `total` bytes of one type, in chunks the OSC cap allows.
fn write_of_size(rig: &mut Rig, total: usize) {
    const CHUNK: usize = 45_000; // a multiple of 3, 60 000 base64 characters
    rig.feed(&osc("type=write"));
    let chunk = vec![b'z'; CHUNK];
    let encoded = encode(&chunk);
    let mut remaining = total;
    while remaining >= CHUNK {
        rig.feed(&wdata("application/octet-stream", &encoded));
        remaining -= CHUNK;
    }
    if remaining > 0 {
        rig.feed(&wdata(
            "application/octet-stream",
            &encode(&chunk[..remaining]),
        ));
    }
}

#[test]
/// The one test that feeds the real cap's worth of data through the parser
/// (slow in a debug build). The boundary itself, exactly at the limit and one
/// byte over, is tested at the unit level against a small limit.
fn a_write_one_byte_past_the_cap_is_efbig_and_the_rest_is_ignored() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    write_of_size(&mut rig, MAX_KITTY_CLIPBOARD_WRITE_BYTES + 1);
    assert_eq!(rig.out(), reply("EFBIG"));
    rig.feed(&wdata("text/plain", &encode(b"more")));
    rig.feed(&end());
    assert_eq!(rig.writes(), no_writes());
    assert_eq!(rig.out(), b"", "answered once");
}

#[test]
fn types_beyond_the_per_write_cap_are_efbig() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write"));
    for index in 0..MAX_KITTY_CLIPBOARD_WRITE_TYPES {
        rig.feed(&wdata(&format!("x/t{index}"), &encode(b"d")));
    }
    assert_eq!(rig.out(), b"", "64 types are accepted");
    rig.feed(&wdata("x/one-too-many", &encode(b"d")));
    assert_eq!(rig.out(), reply("EFBIG"));
}

#[test]
fn aliases_beyond_the_per_write_cap_are_efbig() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write"));
    rig.feed(&wdata("text/plain", &encode(b"d")));
    let names: Vec<String> = (0..=MAX_KITTY_CLIPBOARD_WRITE_TYPES)
        .map(|i| format!("a/{i}"))
        .collect();
    rig.feed(&osc(&format!(
        "type=walias:mime={};{}",
        encode(b"text/plain"),
        encode(names.join(" ").as_bytes())
    )));
    assert_eq!(rig.out(), reply("EFBIG"));
}

// ── Aliases ─────────────────────────────────────────────────────────────────

#[test]
fn walias_names_aliases_of_a_type_and_may_come_before_its_data() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write"));
    rig.feed(&osc(&format!(
        "type=walias:mime={};{}",
        encode(b"text/plain"),
        encode(b"UTF8_STRING  TEXT")
    )));
    rig.feed(&wdata("text/plain", &encode(b"hi")));
    rig.feed(&osc(&format!(
        "type=walias:mime={};{}",
        encode(b"text/plain"),
        encode(b"STRING")
    )));
    rig.feed(&end());
    let seen = single_write(&rig.writes());
    assert_eq!(seen.entries, text(b"hi"));
    assert_eq!(
        seen.aliases,
        vec![
            ("UTF8_STRING".to_owned(), "text/plain".to_owned()),
            ("TEXT".to_owned(), "text/plain".to_owned()),
            ("STRING".to_owned(), "text/plain".to_owned()),
        ]
    );
}

#[test]
fn an_alias_whose_target_never_got_data_is_dropped() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write"));
    rig.feed(&wdata("text/plain", &encode(b"hi")));
    rig.feed(&osc(&format!(
        "type=walias:mime={};{}",
        encode(b"image/png"),
        encode(b"image/x-png")
    )));
    rig.feed(&end());
    assert_eq!(
        single_write(&rig.writes()).aliases,
        Vec::<(String, String)>::new()
    );
}

#[test]
fn walias_without_a_mime_or_with_bad_base64_aborts_the_write() {
    for packet in [
        osc(&format!("type=walias;{}", encode(b"TEXT"))),
        osc(&format!("type=walias:mime={};!!!", encode(b"text/plain"))),
        osc(&format!(
            "type=walias:mime={};{}",
            encode(b"text/plain"),
            encode(b"bad name\x01")
        )),
    ] {
        let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
        rig.feed(&osc("type=write"));
        rig.feed(&packet);
        assert_eq!(rig.out(), reply("EINVAL"));
        rig.feed(&end());
        assert_eq!(rig.writes(), no_writes());
    }
}

// ── Replacement (CW7) ───────────────────────────────────────────────────────

#[test]
fn a_new_write_replaces_the_old_one_and_the_old_one_gets_no_reply() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write:id=old"));
    rig.feed(&wdata("text/plain", &encode(b"first")));
    rig.feed(&osc("type=write:id=new"));
    assert_eq!(rig.out(), b"", "the replaced write is not answered");
    rig.feed(&wdata("text/plain", &encode(b"second")));
    rig.feed(&end());
    let seen = single_write(&rig.writes());
    assert_eq!(seen.entries, text(b"second"));
    assert_eq!(seen.tag.as_deref(), Some("new"));
}

#[test]
fn a_new_write_clears_a_discarding_state() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write"));
    rig.feed(&wdata("text/plain", "!!!"));
    let _ = rig.out();
    rig.feed(&osc("type=write"));
    rig.feed(&wdata("text/plain", &encode(b"fine")));
    rig.feed(&end());
    assert_eq!(single_write(&rig.writes()).entries, text(b"fine"));
}

// ── PRIMARY (CW5) ───────────────────────────────────────────────────────────

#[test]
fn primary_is_written_when_the_host_has_it() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write:loc=primary"));
    rig.feed(&wdata("text/plain", &encode(b"sel")));
    rig.feed(&end());
    let seen = single_write(&rig.writes());
    assert_eq!(seen.entries, text(b"sel"));
    assert_eq!(seen.location, ClipboardLocation::Primary);
    assert_eq!(rig.out(), b"");
}

#[test]
fn primary_without_host_support_is_enosys_at_once_and_the_rest_is_ignored() {
    let mut rig = Rig::new(KittyClipboardSupport {
        mime: ClipboardMimeSupport::AnyMime,
        ..KittyClipboardSupport::CONSERVATIVE
    });
    rig.feed(&osc("type=write:loc=primary:id=p1"));
    assert_eq!(rig.out(), reply_with_id("ENOSYS", "p1"), "before any data");
    rig.feed(&wdata("text/plain", &encode(b"sel")));
    rig.feed(&end());
    assert_eq!(rig.writes(), no_writes());
    assert_eq!(rig.out(), b"", "the rest of the write is ignored");

    // The clipboard itself is unaffected.
    rig.feed(&osc("type=write"));
    rig.feed(&wdata("text/plain", &encode(b"c")));
    rig.feed(&end());
    assert_eq!(single_write(&rig.writes()).entries, text(b"c"));
}

// ── What the backend can carry (EIO) ────────────────────────────────────────

#[test]
fn a_type_a_text_only_backend_cannot_carry_is_eio_and_discards_the_write() {
    let mut rig = Rig::new(KittyClipboardSupport {
        mime: ClipboardMimeSupport::TextOnly,
        ..ANY_MIME_WITH_PRIMARY
    });
    rig.feed(&osc("type=write:id=e1"));
    rig.feed(&wdata("text/plain", &encode(b"keep?")));
    rig.feed(&wdata("image/png", &encode(b"png")));
    assert_eq!(rig.out(), reply_with_id("EIO", "e1"));
    rig.feed(&end());
    assert_eq!(rig.writes(), no_writes(), "the write is discarded whole");
    assert_eq!(rig.out(), b"");
}

#[test]
fn a_text_only_backend_carries_every_spelling_of_plain_text() {
    let mut rig = Rig::new(KittyClipboardSupport {
        mime: ClipboardMimeSupport::TextOnly,
        ..ANY_MIME_WITH_PRIMARY
    });
    rig.feed(&osc("type=write"));
    for mime in [
        "text/plain",
        "TEXT/PLAIN;CHARSET=UTF-8",
        "UTF8_STRING",
        "STRING",
        "TEXT",
    ] {
        rig.feed(&wdata(mime, &encode(b"t")));
    }
    assert_eq!(rig.out(), b"");
    rig.feed(&end());
    assert_eq!(single_write(&rig.writes()).entries.len(), 5);
}

// ── Packets lost to a cap or a cancel, bare items, too many keys ────────────

/// Packets that damage a write in flight, with what each is.
fn damaging_packets() -> Vec<(&'static str, Vec<u8>)> {
    let many_keys: String = (0..20)
        .map(|i| format!("k{i}=v"))
        .collect::<Vec<_>>()
        .join(":");
    vec![
        (
            "cancelled by CAN",
            format!(
                "\x1b]5522;type=wdata:mime={};QUJD\u{18}",
                encode(b"text/plain")
            )
            .into_bytes(),
        ),
        (
            "cancelled by SUB",
            format!(
                "\x1b]5522;type=wdata:mime={};QUJD\u{1a}",
                encode(b"text/plain")
            )
            .into_bytes(),
        ),
        ("over the cap", {
            let mut packet = b"\x1b]5522;type=wdata:mime=dGV4dC9wbGFpbg==;".to_vec();
            packet.extend(std::iter::repeat_n(b'A', 70_000));
            packet.extend_from_slice(b"\x1b\\");
            packet
        }),
        ("a bare item", osc("type=wdata:oops")),
        ("a bare item on a read", osc("type=read:oops")),
        ("an unknown type with a bare item", osc("type=bogus:oops")),
        ("too many keys", osc(&format!("type=wdata:{many_keys}"))),
    ]
}

#[test]
fn a_damaged_packet_aborts_a_write_in_flight_with_einval() {
    for (what, packet) in damaging_packets() {
        let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
        rig.feed(&osc("type=write:id=d1"));
        rig.feed(&wdata("text/plain", &encode(b"data")));
        rig.feed(&packet);
        assert_eq!(rig.out(), reply_with_id("EINVAL", "d1"), "{what}");
        rig.feed(&end());
        assert_eq!(rig.writes(), no_writes(), "{what}: the write is lost");
        assert_eq!(rig.out(), b"", "{what}: answered once");
    }
}

#[test]
fn a_damaged_packet_with_no_write_in_flight_does_nothing() {
    for (what, packet) in damaging_packets() {
        let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
        rig.feed(&packet);
        assert_eq!(rig.out(), b"", "{what}");
        assert_eq!(rig.writes(), no_writes(), "{what}");
    }
}

#[test]
fn a_damaged_packet_after_the_write_already_failed_is_not_answered_again() {
    for (what, packet) in damaging_packets() {
        let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
        rig.feed(&osc("type=write"));
        rig.feed(&wdata("text/plain", "!!!"));
        let _ = rig.out();
        rig.feed(&packet);
        assert_eq!(rig.out(), b"", "{what}");
    }
}

#[test]
fn a_bare_item_on_a_new_write_replaces_quietly() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write:id=old"));
    rig.feed(&osc("type=write:oops:id=new"));
    assert_eq!(rig.out(), b"");
    rig.feed(&wdata("text/plain", &encode(b"n")));
    rig.feed(&end());
    assert_eq!(single_write(&rig.writes()).tag.as_deref(), Some("new"));
}

#[test]
fn an_unknown_type_without_a_bare_item_leaves_a_write_alone() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write"));
    rig.feed(&wdata("text/plain", &encode(b"a")));
    rig.feed(&osc("type=bogus"));
    rig.feed(&osc("type=read"));
    assert_eq!(rig.out(), b"");
    rig.feed(&end());
    assert_eq!(single_write(&rig.writes()).entries, text(b"a"));
}

// ── Debug output ────────────────────────────────────────────────────────────

#[test]
fn debug_output_of_a_handler_with_an_unfinished_write_shows_no_content() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write:id=tagsecret"));
    rig.feed(&wdata(
        "application/x-hushed-type",
        &encode(b"SECRETPAYLOA"),
    ));
    rig.feed(&osc(&format!(
        "type=walias:mime={};{}",
        encode(b"application/x-hushed-type"),
        encode(b"alias/hushed")
    )));
    for shown in [
        format!("{:?}", rig.state.handler),
        format!("{:#?}", rig.state.handler),
    ] {
        assert!(
            shown.contains("WriteInFlight"),
            "the write is in the handler's Debug output"
        );
        for leaked in ["SECRETPAYLOA", "hushed", "tagsecret"] {
            assert!(
                !shown.contains(leaked),
                "{leaked:?} leaked into the Debug output"
            );
        }
        // The payload as a byte list, in either Debug form: "SECRET" is
        // 83, 69, 67, 82, 69, 84. With whitespace removed, the compact and
        // the pretty layout read the same, so one check covers both. Neither
        // check can be met by a lone number elsewhere in the output: the
        // process-wide generation counters print whatever value the other
        // tests in this binary have advanced them to, as `Generation(83,)`.
        let squeezed: String = shown.chars().filter(|c| !c.is_whitespace()).collect();
        for leaked in ["[83,69", "83,69,67,82,69,84"] {
            assert!(
                !squeezed.contains(leaked),
                "the payload's bytes ({leaked}) leaked into the Debug output"
            );
        }
    }
}

// ── Reset ───────────────────────────────────────────────────────────────────

#[test]
fn ris_drops_a_write_in_flight_without_a_reply() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write:id=r1"));
    rig.feed(&wdata("text/plain", &encode(b"gone")));
    rig.feed(b"\x1bc");
    assert!(rig.out().is_empty(), "a reset answers nothing");
    rig.feed(&wdata("text/plain", &encode(b"after")));
    rig.feed(&end());
    assert_eq!(rig.writes(), no_writes());
    assert_eq!(rig.out(), b"");
}

#[test]
fn decstr_keeps_a_write_in_flight_like_the_other_in_flight_transfers() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write:id=r2"));
    // One padded stream, cut where the first half is a whole quantum.
    let encoded = encode(b"abcd");
    let (first, second) = encoded.split_at(4);
    rig.feed(&wdata("text/plain", first));
    rig.feed(b"\x1b[!p");
    rig.feed(&wdata("text/plain", second));
    rig.feed(&end());
    let seen = single_write(&rig.writes());
    assert_eq!(seen.entries, text(b"abcd"));
    assert_eq!(seen.tag.as_deref(), Some("r2"));
}

// ── Framing and ordering ────────────────────────────────────────────────────

#[test]
fn the_reply_is_s8c1t_framed() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(b"\x1b G");
    rig.feed(&osc("type=write:id=s1"));
    rig.feed(&wdata("text/plain", "!!!"));
    let mut expected = vec![0x9d];
    expected.extend_from_slice(b"5522;type=write:status=EINVAL:id=s1");
    expected.push(0x9c);
    assert_eq!(rig.out(), expected);

    rig.state
        .handler
        .handle_gui_reply(&GuiReply::KittyClipboardWrite {
            tag: RequestTag::sanitise(b"s1"),
            status: KittyClipboardStatus::Done,
        });
    let mut expected = vec![0x9d];
    expected.extend_from_slice(b"5522;type=write:status=DONE:id=s1");
    expected.push(0x9c);
    assert_eq!(rig.out(), expected);
}

#[test]
fn an_error_reply_precedes_a_following_da1_reply_in_the_same_read() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write"));
    let mut input = wdata("text/plain", "!!!");
    input.extend_from_slice(b"\x1b[c");
    rig.feed(&input);
    let out = rig.out();
    let osc_reply = reply("EINVAL");
    assert!(out.starts_with(&osc_reply), "got {out:?}");
    assert!(out.len() > osc_reply.len(), "the DA1 reply follows");
}

#[test]
fn the_id_is_sanitised_before_it_is_echoed() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write:id=a b\u{7}c;d"));
    // `;` ends the metadata, so the id is cut there; the rest is payload.
    rig.feed(&wdata("text/plain", "!!!"));
    let out = rig.out();
    assert!(
        out.windows(5).any(|w| w == b":id=a") && !out.contains(&0x07),
        "got {out:?}"
    );
    assert!(
        out[1..out.len() - 2].iter().all(|b| *b >= 0x20),
        "no control bytes: {out:?}"
    );
}

#[test]
fn nothing_of_a_write_is_shown_by_debug() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write"));
    rig.feed(&wdata("text/plain", &encode(b"TOPSECRETDATA")));
    rig.feed(&end());
    let shown = format!("{:?}", rig.writes());
    assert!(!shown.contains("SECRET"), "got {shown}");
    assert!(!shown.contains("text/plain"), "got {shown}");
}

// ── Reads ───────────────────────────────────────────────────────────────────
//
// A read is answered in stages: the PTY thread checks the policy and asks the
// user, the GUI reads the selection, and the PTY thread streams the answer. The
// tests play the other two parts: they answer the consent request and send the
// `GuiReply` the GUI would. Expected bytes are literal, with base64 worked out
// by hand.

/// A host that lets reads be offered to the user.
const ASKING: KittyClipboardSupport = KittyClipboardSupport {
    read_policy: KittyClipboardReadPolicy::Ask,
    ..ANY_MIME_WITH_PRIMARY
};

/// A host whose user has switched reads off.
const REFUSING: KittyClipboardSupport = ANY_MIME_WITH_PRIMARY;

/// A host with reads on and no PRIMARY selection.
const ASKING_WITHOUT_PRIMARY: KittyClipboardSupport = KittyClipboardSupport {
    primary: PrimarySelection::Unavailable,
    ..ASKING
};

/// The request for `names`, with `meta` (for example `:id=r1`) after the type.
fn read_of(meta: &str, names: &[&str]) -> Vec<u8> {
    osc(&format!(
        "type=read{meta};{}",
        encode(names.join(" ").as_bytes())
    ))
}

/// `:name=` and `:pw=` metadata, base64 encoded as the protocol requires.
fn credentials(name: &str, pw: &str) -> String {
    format!(
        ":name={}:pw={}",
        encode(name.as_bytes()),
        encode(pw.as_bytes())
    )
}

/// A read answer packet, 7-bit framed. `rest` follows `type=read:status=`.
fn read_reply(rest: &str) -> Vec<u8> {
    format!("\x1b]5522;type=read:status={rest}\x1b\\").into_bytes()
}

fn joined(parts: &[Vec<u8>]) -> Vec<u8> {
    parts.concat()
}

/// What the GUI answers a read of `types` with.
fn data_reply(id: &str, types: &[(&str, &[u8])]) -> GuiReply {
    GuiReply::KittyClipboardData {
        tag: RequestTag::sanitise(id.as_bytes()),
        outcome: KittyClipboardReadOutcome::Types(
            types
                .iter()
                .map(|(name, bytes)| ((*name).to_owned(), Arc::from(*bytes)))
                .collect(),
        ),
    }
}

fn listing_reply(id: &str, names: &[&str]) -> GuiReply {
    GuiReply::KittyClipboardData {
        tag: RequestTag::sanitise(id.as_bytes()),
        outcome: KittyClipboardReadOutcome::List(names.iter().map(|n| (*n).to_owned()).collect()),
    }
}

/// What a drained list of window commands holds that a read cares about.
struct ReadCommands {
    consents: Vec<(ConsentId, ConsentProtocol, SessionChoice)>,
    reads: Vec<(Option<String>, ClipboardLocation, KittyClipboardReadRequest)>,
}

impl ReadCommands {
    /// Whether neither a prompt nor a read was queued.
    const fn is_quiet(&self) -> bool {
        self.consents.is_empty() && self.reads.is_empty()
    }
}

impl Rig {
    fn read_commands(&mut self) -> ReadCommands {
        let mut seen = ReadCommands {
            consents: Vec::new(),
            reads: Vec::new(),
        };
        for command in std::mem::take(&mut self.state.window_commands) {
            match command {
                WindowManipulation::RequestConsent {
                    id,
                    protocol,
                    session,
                } => seen.consents.push((id, protocol, session)),
                WindowManipulation::ReadClipboardContent {
                    tag,
                    location,
                    request,
                } => seen
                    .reads
                    .push((tag.map(|t| t.as_str().to_owned()), location, request)),
                _ => {}
            }
        }
        seen
    }

    fn answer_consent(&mut self, id: ConsentId, decision: ConsentDecision) -> ConsentReceipt {
        self.state
            .deliver_consent(id, ConsentAnswer::Decided(decision))
    }

    fn gui_answers(&mut self, reply: &GuiReply) {
        self.state.handler.handle_gui_reply(reply);
    }
}

/// The names a read request carries.
fn names_of(request: &KittyClipboardReadRequest) -> Vec<String> {
    match request {
        KittyClipboardReadRequest::Types(names) => names
            .iter()
            .map(|n| String::from_utf8_lossy(n.as_slice()).into_owned())
            .collect(),
        KittyClipboardReadRequest::List => panic!("expected a read of types"),
    }
}

/// Run a read of `text/plain` with `meta` through consent, answering with
/// `decision`, and return the consent request that was asked.
fn ask_and_answer(
    rig: &mut Rig,
    meta: &str,
    decision: ConsentDecision,
) -> (ConsentProtocol, SessionChoice) {
    rig.feed(&read_of(meta, &["text/plain"]));
    let seen = rig.read_commands();
    let [(id, protocol, session)] = seen.consents.as_slice() else {
        panic!("one consent request, got {}", seen.consents.len());
    };
    let (id, protocol, session) = (*id, protocol.clone(), *session);
    assert!(seen.reads.is_empty(), "nothing is read before the answer");
    let _ = rig.answer_consent(id, decision);
    (protocol, session)
}

#[test]
fn a_listing_is_served_with_no_prompt_and_streamed_after_the_gui_answers() {
    let mut rig = Rig::new(ASKING);
    rig.feed(&osc("type=read:id=l1;."));
    let seen = rig.read_commands();
    assert!(seen.consents.is_empty(), "a listing never prompts");
    assert_eq!(
        seen.reads,
        vec![(
            Some("l1".to_owned()),
            ClipboardLocation::Clipboard,
            KittyClipboardReadRequest::List
        )]
    );
    assert_eq!(rig.out(), b"", "nothing is sent until the GUI answers");

    rig.gui_answers(&listing_reply("l1", &["text/plain", "image/png"]));
    assert_eq!(
        rig.out(),
        joined(&[
            read_reply("OK:id=l1"),
            read_reply("DATA:id=l1:mime=Lg==;dGV4dC9wbGFpbiBpbWFnZS9wbmcK"),
            read_reply("DONE:id=l1"),
        ])
    );
}

#[test]
fn the_base64_form_of_the_dot_is_a_listing_too() {
    let mut rig = Rig::new(ASKING);
    rig.feed(&osc("type=read;Lg=="));
    let seen = rig.read_commands();
    assert!(matches!(seen.consents.as_slice(), []));
    assert_eq!(seen.reads.len(), 1);
    assert_eq!(seen.reads[0].2, KittyClipboardReadRequest::List);
}

#[test]
fn an_empty_listing_is_ok_one_empty_listing_data_then_done() {
    let mut rig = Rig::new(ASKING);
    rig.feed(&osc("type=read;."));
    let _ = rig.read_commands();
    rig.gui_answers(&listing_reply("", &[]));
    assert_eq!(
        rig.out(),
        joined(&[
            read_reply("OK"),
            read_reply("DATA:mime=Lg=="),
            read_reply("DONE")
        ])
    );
}

#[test]
fn an_unpadded_read_payload_is_ignored_with_no_reply() {
    let mut rig = Rig::new(ASKING);
    // "text/plain" is 10 bytes, so its base64 is padded; strip it.
    let payload = encode(b"text/plain");
    rig.feed(&osc(&format!(
        "type=read;{}",
        payload.trim_end_matches('=')
    )));
    assert_eq!(rig.out(), b"");
    let seen = rig.read_commands();
    assert!(seen.consents.is_empty() && seen.reads.is_empty());
}

#[test]
fn a_read_may_separate_names_with_newlines_and_tabs() {
    let mut rig = Rig::new(ASKING);
    rig.feed(&osc(&format!(
        "type=read:id=w1;{}",
        encode(b"text/plain\nimage/png\ttext/html")
    )));
    let id = rig.read_commands().consents[0].0;
    let _ = rig.answer_consent(id, ConsentDecision::Allowed);
    let seen = rig.read_commands();
    assert_eq!(
        names_of(&seen.reads[0].2),
        ["text/plain", "image/png", "text/html"]
    );
}

#[test]
fn a_long_listing_is_chunked_at_4096_raw_bytes() {
    let names: Vec<String> = (0..600).map(|n| format!("application/x-t{n:04}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut rig = Rig::new(ASKING);
    rig.feed(&osc("type=read:id=big;."));
    let _ = rig.read_commands();
    rig.gui_answers(&listing_reply("big", &refs));

    let out = String::from_utf8(rig.out()).expect("ASCII");
    let mut text = Vec::new();
    let mut data_packets = 0;
    for packet in out.split("\x1b\\").filter(|p| !p.is_empty()) {
        let Some((head, payload)) = packet.rsplit_once(';') else {
            continue;
        };
        if head.contains("status=DATA") {
            data_packets += 1;
            assert!(head.contains(":mime=Lg=="), "{head}");
            let raw = decode(payload.as_bytes()).expect("base64");
            assert!(raw.len() <= KITTY_CLIPBOARD_DATA_CHUNK_BYTES);
            text.extend(raw);
        }
    }
    assert!(data_packets >= 2, "{data_packets}");
    let mut expected = names.join(" ");
    expected.push('\n');
    assert_eq!(text, expected.into_bytes());
}

#[test]
fn a_read_asks_first_and_an_allow_streams_the_data_in_order() {
    let mut rig = Rig::new(ASKING);
    let (protocol, session) = ask_and_answer(&mut rig, ":id=r1", ConsentDecision::Allowed);
    assert_eq!(
        protocol,
        ConsentProtocol::clipboard(ClipboardOperation::Read, ConsentLocation::Clipboard, None)
    );
    assert_eq!(session, SessionChoice::NotOffered);

    let seen = rig.read_commands();
    assert_eq!(
        seen.reads,
        vec![(
            Some("r1".to_owned()),
            ClipboardLocation::Clipboard,
            KittyClipboardReadRequest::Types(vec![
                freminal_common::buffer_states::kitty_clipboard::ClipboardBytes::new(
                    b"text/plain".to_vec()
                )
            ])
        )]
    );
    assert_eq!(rig.out(), b"");

    rig.gui_answers(&data_reply(
        "r1",
        &[("text/plain", b"hello"), ("image/png", b"ab")],
    ));
    assert_eq!(
        rig.out(),
        joined(&[
            read_reply("OK:id=r1"),
            read_reply("DATA:id=r1:mime=dGV4dC9wbGFpbg==;aGVsbG8="),
            read_reply("DATA:id=r1:mime=aW1hZ2UvcG5n;YWI="),
            read_reply("DONE:id=r1"),
        ])
    );
}

#[test]
fn a_denied_read_is_eperm_and_nothing_is_read() {
    let mut rig = Rig::new(ASKING);
    let _ = ask_and_answer(&mut rig, ":id=d1", ConsentDecision::Denied);
    assert_eq!(rig.out(), read_reply("EPERM:id=d1"));
    assert!(rig.read_commands().is_quiet());
}

#[test]
fn a_request_nobody_could_be_asked_about_is_ebusy_not_eperm() {
    for reason in [
        ConsentNotAsked::ReportBudgetFull,
        ConsentNotAsked::PromptQueueFull,
    ] {
        let mut rig = Rig::new(ASKING);
        rig.feed(&read_of(":id=n1", &["text/plain"]));
        let seen = rig.read_commands();
        let id = seen.consents[0].0;
        let receipt = rig
            .state
            .deliver_consent(id, ConsentAnswer::NotAsked(reason));
        assert!(matches!(receipt, ConsentReceipt::NotAsked { .. }));
        assert_eq!(rig.out(), read_reply("EBUSY:id=n1"), "{reason:?}");
        assert!(rig.read_commands().is_quiet());
    }
}

#[test]
fn the_prompt_shows_the_claimed_name_sanitised_and_never_decides_the_requester() {
    let mut rig = Rig::new(ASKING);
    rig.feed(&read_of(
        &format!(":name={}", encode("my\u{1b}[31mapp\u{202e}".as_bytes())),
        &["text/plain"],
    ));
    let seen = rig.read_commands();
    assert_eq!(
        seen.consents[0].1,
        ConsentProtocol::clipboard(
            ClipboardOperation::Read,
            ConsentLocation::Clipboard,
            Some("my[31mapp")
        )
    );
    assert_eq!(seen.consents[0].2, SessionChoice::NotOffered);
}

#[test]
fn a_primary_read_asks_about_primary_and_answers_loc_on_ok_only() {
    let mut rig = Rig::new(ASKING);
    let (protocol, _) = ask_and_answer(&mut rig, ":id=p1:loc=primary", ConsentDecision::Allowed);
    assert_eq!(
        protocol,
        ConsentProtocol::clipboard(ClipboardOperation::Read, ConsentLocation::Primary, None)
    );
    let seen = rig.read_commands();
    assert_eq!(seen.reads[0].1, ClipboardLocation::Primary);
    rig.gui_answers(&data_reply("p1", &[("text/plain", b"x")]));
    assert_eq!(
        rig.out(),
        joined(&[
            read_reply("OK:loc=primary:id=p1"),
            read_reply("DATA:id=p1:mime=dGV4dC9wbGFpbg==;eA=="),
            read_reply("DONE:id=p1"),
        ])
    );
}

#[test]
fn a_session_allow_skips_the_prompt_for_the_next_read_with_the_same_password() {
    let mut rig = Rig::new(ASKING);
    let meta = format!(":id=s1{}", credentials("app", "hunter2"));
    let (_, session) = ask_and_answer(&mut rig, &meta, ConsentDecision::AllowedForSession);
    assert_eq!(
        session,
        SessionChoice::Offered,
        "pw and name offer a session"
    );
    assert_eq!(
        rig.read_commands().reads.len(),
        1,
        "the first read goes ahead"
    );
    rig.gui_answers(&data_reply("s1", &[("text/plain", b"one")]));
    let _ = rig.out();

    rig.feed(&read_of(
        &format!(":id=s2{}", credentials("app", "hunter2")),
        &["text/plain"],
    ));
    let seen = rig.read_commands();
    assert!(seen.consents.is_empty(), "no prompt the second time");
    assert_eq!(seen.reads.len(), 1);
    rig.gui_answers(&data_reply("s2", &[("text/plain", b"two")]));
    let out = rig.out();
    assert!(out.starts_with(&read_reply("OK:id=s2")), "{out:?}");
}

#[test]
fn an_allow_for_one_session_read_does_not_cover_another_password_a_missing_name_or_a_missing_pw() {
    let mut rig = Rig::new(ASKING);
    let meta = format!(":id=s1{}", credentials("app", "hunter2"));
    let _ = ask_and_answer(&mut rig, &meta, ConsentDecision::AllowedForSession);
    let _ = rig.read_commands();
    rig.gui_answers(&data_reply("s1", &[("text/plain", b"one")]));
    let _ = rig.out();

    let other_password = credentials("app", "hunter3");
    let pw_without_name = format!(":pw={}", encode(b"hunter2"));
    let name_without_pw = format!(":name={}", encode(b"app"));
    for (what, meta) in [
        ("another password", other_password),
        ("pw without name", pw_without_name),
        ("name without pw", name_without_pw),
    ] {
        rig.feed(&read_of(&meta, &["text/plain"]));
        let seen = rig.read_commands();
        assert_eq!(seen.consents.len(), 1, "{what} prompts");
        assert!(seen.reads.is_empty(), "{what}");
        let _ = rig.answer_consent(seen.consents[0].0, ConsentDecision::Denied);
        assert_eq!(rig.out(), read_reply("EPERM"), "{what}");
    }
}

#[test]
fn a_password_without_a_name_prompts_with_no_session_choice() {
    let mut rig = Rig::new(ASKING);
    let meta = format!(":pw={}", encode(b"hunter2"));
    let (_, session) = ask_and_answer(&mut rig, &meta, ConsentDecision::Allowed);
    assert_eq!(session, SessionChoice::NotOffered);
}

#[test]
fn an_empty_password_is_no_password() {
    let mut rig = Rig::new(ASKING);
    let meta = credentials("app", "");
    let (_, session) = ask_and_answer(&mut rig, &meta, ConsentDecision::AllowedForSession);
    assert_eq!(session, SessionChoice::NotOffered);
    let _ = rig.read_commands();
    rig.gui_answers(&data_reply("", &[]));
    let _ = rig.out();
    rig.feed(&read_of(&meta, &["text/plain"]));
    assert_eq!(rig.read_commands().consents.len(), 1, "still prompts");
}

#[test]
fn an_allow_without_a_session_offer_stores_nothing() {
    let mut rig = Rig::new(ASKING);
    // `AllowedForSession` arrives although none was offered (no password).
    let _ = ask_and_answer(&mut rig, "", ConsentDecision::AllowedForSession);
    let _ = rig.read_commands();
    rig.gui_answers(&data_reply("", &[]));
    let _ = rig.out();
    rig.feed(&read_of("", &["text/plain"]));
    assert_eq!(rig.read_commands().consents.len(), 1);
}

#[test]
fn the_allow_list_survives_ris_and_decstr() {
    for (what, reset) in [("RIS", &b"\x1bc"[..]), ("DECSTR", &b"\x1b[!p"[..])] {
        let mut rig = Rig::new(ASKING);
        let meta = format!(":id=a1{}", credentials("app", "hunter2"));
        let _ = ask_and_answer(&mut rig, &meta, ConsentDecision::AllowedForSession);
        let _ = rig.read_commands();
        rig.gui_answers(&data_reply("a1", &[("text/plain", b"x")]));
        let _ = rig.out();

        rig.feed(reset);
        let _ = rig.out();
        rig.feed(&read_of(&meta, &["text/plain"]));
        let seen = rig.read_commands();
        assert!(seen.consents.is_empty(), "{what}: no prompt");
        assert_eq!(seen.reads.len(), 1, "{what}");
    }
}

#[test]
fn a_reset_leaves_a_read_in_flight_alone() {
    let mut rig = Rig::new(ASKING);
    rig.feed(&read_of(":id=f1", &["text/plain"]));
    let id = rig.read_commands().consents[0].0;
    rig.feed(b"\x1bc");
    let _ = rig.answer_consent(id, ConsentDecision::Allowed);
    assert_eq!(rig.read_commands().reads.len(), 1, "the read carries on");
    rig.feed(b"\x1b[!p");
    rig.gui_answers(&data_reply("f1", &[("text/plain", b"x")]));
    let out = rig.out();
    assert!(out.starts_with(&read_reply("OK:id=f1")), "{out:?}");
}

#[test]
fn a_second_read_is_ebusy_while_a_prompt_is_open_while_the_gui_has_one_and_while_streaming() {
    let mut rig = Rig::new(ASKING);
    rig.feed(&read_of(":id=first", &["text/plain"]));
    let id = rig.read_commands().consents[0].0;

    rig.feed(&read_of(":id=second", &["text/plain"]));
    assert_eq!(rig.out(), read_reply("EBUSY:id=second"), "while asking");
    assert!(rig.read_commands().consents.is_empty(), "no second prompt");

    let _ = rig.answer_consent(id, ConsentDecision::Allowed);
    assert_eq!(rig.read_commands().reads.len(), 1);
    rig.feed(&osc("type=read:id=third;."));
    assert_eq!(rig.out(), read_reply("EBUSY:id=third"), "with the GUI");
    assert!(rig.read_commands().is_quiet());

    rig.gui_answers(&data_reply("first", &[("text/plain", b"x")]));
    let out = rig.out();
    assert!(out.starts_with(&read_reply("OK:id=first")), "{out:?}");
    // Streamed to the end in one pump: the read is no longer in flight.
    rig.feed(&osc("type=read:id=fourth;."));
    assert_eq!(rig.read_commands().reads.len(), 1, "free again after DONE");
}

#[test]
fn a_second_read_is_ebusy_after_the_first_ones_answer_has_been_streamed() {
    let mut rig = Rig::new(ASKING);
    rig.feed(&osc("type=read:id=big;."));
    assert_eq!(rig.read_commands().reads.len(), 1);
    // The writer has no room, so the answer's stream stays running.
    rig.block_writer();
    rig.gui_answers(&listing_reply("big", &["text/plain"]));
    assert_ne!(
        rig.state.handler.pump_paced_replies(PumpTrigger::Timer),
        PacedProgress::Idle,
        "the stream is not finished"
    );

    rig.feed(&osc("type=read:id=late;."));
    assert!(rig.read_commands().reads.is_empty(), "not served");
    let mut all = rig.out();
    all.extend(pump_until_idle(&mut rig));
    assert_eq!(wire_shape(&all), ["S", "EBUSY"]);
    assert!(
        packets_of(&all)
            .last()
            .is_some_and(|last| last.ends_with("status=EBUSY:id=late")),
        "after the read's DONE"
    );
}

#[test]
fn an_ebusy_with_no_id_for_a_second_read_waits_for_the_first_ones_done() {
    let mut rig = Rig::new(ASKING);
    rig.feed(&osc("type=read;."));
    assert_eq!(rig.read_commands().reads.len(), 1);
    rig.block_writer();
    rig.gui_answers(&listing_reply("", &["text/plain"]));
    rig.feed(&osc("type=read;."));
    let mut all = rig.out();
    all.extend(pump_until_idle(&mut rig));

    assert_eq!(wire_shape(&all), ["S", "EBUSY"]);
    let text = String::from_utf8_lossy(&all);
    assert!(
        text.ends_with("status=DONE\x1b\\\x1b]5522;type=read:status=EBUSY\x1b\\"),
        "{text:?}"
    );
}

#[test]
fn a_dropped_read_command_is_answered_ebusy_and_frees_the_pane() {
    // The PTY thread answers a read the GUI never saw (over its report budget)
    // with this reply.
    let mut rig = Rig::new(ASKING);
    rig.feed(&osc("type=read:id=x1;."));
    let _ = rig.read_commands();
    rig.gui_answers(&GuiReply::KittyClipboardData {
        tag: RequestTag::sanitise(b"x1"),
        outcome: KittyClipboardReadOutcome::Error(KittyClipboardStatus::Ebusy),
    });
    assert_eq!(rig.out(), read_reply("EBUSY:id=x1"));
    rig.feed(&osc("type=read;."));
    assert_eq!(rig.read_commands().reads.len(), 1);
}

#[test]
fn a_gui_error_is_one_status_packet() {
    let mut rig = Rig::new(ASKING);
    rig.feed(&osc("type=read:id=e1;."));
    let _ = rig.read_commands();
    rig.gui_answers(&GuiReply::KittyClipboardData {
        tag: RequestTag::sanitise(b"e1"),
        outcome: KittyClipboardReadOutcome::Error(KittyClipboardStatus::Enosys),
    });
    assert_eq!(rig.out(), read_reply("ENOSYS:id=e1"));
}

#[test]
fn a_gui_answer_with_no_read_waiting_is_ignored() {
    let mut rig = Rig::new(ASKING);
    rig.gui_answers(&data_reply("zz", &[("text/plain", b"x")]));
    assert_eq!(rig.out(), b"");
}

#[test]
fn an_invalid_read_is_ignored_with_no_reply_and_no_command() {
    let bare_item = osc("type=read:oops;.");
    let bad_name = osc(&format!("type=read:name=!!!;{}", encode(b"text/plain")));
    let bad_pw = osc(&format!("type=read:pw=!!!;{}", encode(b"text/plain")));
    for (what, packet) in [
        ("no payload", osc("type=read")),
        ("an empty payload", osc("type=read;")),
        ("a payload that is not base64", osc("type=read;!!!")),
        ("only spaces", read_of("", &["   "])),
        ("bad base64 in name", bad_name),
        ("bad base64 in pw", bad_pw),
        ("a bare metadata item", bare_item),
    ] {
        let mut rig = Rig::new(ASKING);
        rig.feed(&packet);
        assert_eq!(rig.out(), b"", "{what}");
        let seen = rig.read_commands();
        assert!(seen.consents.is_empty() && seen.reads.is_empty(), "{what}");
    }
}

#[test]
fn an_invalid_read_is_ignored_even_while_another_is_in_flight() {
    let mut rig = Rig::new(ASKING);
    rig.feed(&read_of(":id=first", &["text/plain"]));
    let _ = rig.read_commands();
    rig.feed(&osc("type=read:id=bad;"));
    assert_eq!(rig.out(), b"", "not EBUSY");
}

#[test]
fn reads_are_refused_with_eperm_when_the_policy_is_off_listing_included() {
    for (what, packet) in [
        ("a read", read_of(":id=o1", &["text/plain"])),
        ("a listing", osc("type=read:id=o1;.")),
    ] {
        let mut rig = Rig::new(REFUSING);
        rig.feed(&packet);
        assert_eq!(rig.out(), read_reply("EPERM:id=o1"), "{what}");
        let seen = rig.read_commands();
        assert!(seen.consents.is_empty() && seen.reads.is_empty(), "{what}");
    }
}

#[test]
fn a_policy_switched_off_while_the_prompt_is_open_refuses_the_read() {
    let mut rig = Rig::new(ASKING);
    rig.feed(&read_of(":id=w1", &["text/plain"]));
    let id = rig.read_commands().consents[0].0;
    rig.state.handler.set_host_capabilities(HostCapabilities {
        kitty_clipboard: REFUSING,
        ..HostCapabilities::default()
    });
    let _ = rig.answer_consent(id, ConsentDecision::Allowed);
    assert_eq!(rig.out(), read_reply("EPERM:id=w1"));
    assert!(rig.read_commands().reads.is_empty(), "nothing was read");
}

#[test]
fn an_unavailable_primary_is_enosys_for_a_read_and_for_a_listing() {
    for (what, packet) in [
        ("a read", read_of(":id=n1:loc=primary", &["text/plain"])),
        ("a listing", osc("type=read:id=n1:loc=primary;.")),
    ] {
        let mut rig = Rig::new(ASKING_WITHOUT_PRIMARY);
        rig.feed(&packet);
        assert_eq!(rig.out(), read_reply("ENOSYS:id=n1"), "{what}");
        let seen = rig.read_commands();
        assert!(seen.consents.is_empty() && seen.reads.is_empty(), "{what}");
    }
}

#[test]
fn the_clipboard_still_reads_when_primary_is_unavailable() {
    let mut rig = Rig::new(ASKING_WITHOUT_PRIMARY);
    rig.feed(&osc("type=read;."));
    assert_eq!(rig.read_commands().reads.len(), 1);
}

#[test]
fn more_than_the_type_cap_keeps_the_first_names_and_asks_once() {
    let names: Vec<String> = (0..MAX_KITTY_CLIPBOARD_READ_TYPES + 6)
        .map(|n| format!("x/{n}"))
        .collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut rig = Rig::new(ASKING);
    rig.feed(&read_of(":id=m1", &refs));
    let id = rig.read_commands().consents[0].0;
    let _ = rig.answer_consent(id, ConsentDecision::Allowed);
    let seen = rig.read_commands();
    assert_eq!(
        names_of(&seen.reads[0].2),
        names[..MAX_KITTY_CLIPBOARD_READ_TYPES].to_vec()
    );
    assert_eq!(rig.out(), b"", "no EFBIG: a read has no such code");
}

#[test]
fn duplicate_and_unusable_names_are_left_out_of_the_request() {
    let mut rig = Rig::new(ASKING);
    rig.feed(&read_of(
        ":id=u1",
        &["text/plain", "text/plain", "bad\u{1}name", "image/png"],
    ));
    let id = rig.read_commands().consents[0].0;
    let _ = rig.answer_consent(id, ConsentDecision::Allowed);
    let seen = rig.read_commands();
    assert_eq!(names_of(&seen.reads[0].2), ["text/plain", "image/png"]);
}

#[test]
fn a_read_of_only_unusable_names_is_ok_then_done_without_a_prompt() {
    let mut rig = Rig::new(ASKING);
    rig.feed(&read_of(":id=z1", &["bad\u{1}name"]));
    let seen = rig.read_commands();
    assert!(seen.consents.is_empty() && seen.reads.is_empty());
    assert_eq!(
        rig.out(),
        joined(&[read_reply("OK:id=z1"), read_reply("DONE:id=z1")])
    );
}

#[test]
fn a_type_the_gui_could_not_read_is_simply_absent() {
    let mut rig = Rig::new(ASKING);
    rig.feed(&read_of(":id=o2", &["text/plain", "image/png"]));
    let id = rig.read_commands().consents[0].0;
    let _ = rig.answer_consent(id, ConsentDecision::Allowed);
    let _ = rig.read_commands();
    rig.gui_answers(&data_reply("o2", &[("image/png", b"ab")]));
    assert_eq!(
        rig.out(),
        joined(&[
            read_reply("OK:id=o2"),
            read_reply("DATA:id=o2:mime=aW1hZ2UvcG5n;YWI="),
            read_reply("DONE:id=o2"),
        ])
    );
    rig.feed(&read_of(":id=o3", &["text/plain"]));
    let id = rig.read_commands().consents[0].0;
    let _ = rig.answer_consent(id, ConsentDecision::Allowed);
    let _ = rig.read_commands();
    rig.gui_answers(&data_reply("o3", &[]));
    assert_eq!(
        rig.out(),
        joined(&[read_reply("OK:id=o3"), read_reply("DONE:id=o3")]),
        "none available"
    );
}

#[test]
fn data_chunks_are_at_most_4096_raw_bytes_each_padded() {
    let total = KITTY_CLIPBOARD_DATA_CHUNK_BYTES * 2 + 1;
    let data = vec![b'x'; total];
    let mut rig = Rig::new(ASKING);
    rig.feed(&read_of(":id=c1", &["text/plain"]));
    let id = rig.read_commands().consents[0].0;
    let _ = rig.answer_consent(id, ConsentDecision::Allowed);
    let _ = rig.read_commands();
    rig.gui_answers(&data_reply("c1", &[("text/plain", &data)]));

    let out = String::from_utf8(rig.out()).expect("ASCII");
    let lens: Vec<usize> = out
        .split("\x1b\\")
        .filter(|p| p.contains("status=DATA"))
        .map(|p| p.rsplit_once(';').expect("a payload").1.len())
        .collect();
    // 4096 raw bytes is 5464 characters with padding; one byte is `eA==`.
    assert_eq!(lens, vec![5464, 5464, 4]);
}

#[test]
fn a_multi_megabyte_read_is_paced_under_a_stalled_writer_and_nothing_is_dropped() {
    const TOTAL: usize = 3 * 1024 * 1024 + 17;
    let data: Vec<u8> = (0..TOTAL)
        .map(|n| u8::try_from(n % 251).unwrap_or(0))
        .collect();

    let (tx, rx) = crossbeam_channel::bounded::<PtyWrite>(1024);
    let queued = Arc::new(AtomicUsize::new(0));
    let mut state = TerminalState::new(tx, None);
    state.handler.set_reply_budget(Arc::clone(&queued));
    state.handler.set_host_capabilities(HostCapabilities {
        kitty_clipboard: ASKING,
        ..HostCapabilities::default()
    });
    state.handle_incoming_data(&read_of(":id=big", &["application/octet-stream"]));
    let id = std::mem::take(&mut state.window_commands)
        .into_iter()
        .find_map(|c| match c {
            WindowManipulation::RequestConsent { id, .. } => Some(id),
            _ => None,
        })
        .expect("a consent request");
    let _ = state.deliver_consent(id, ConsentAnswer::Decided(ConsentDecision::Allowed));
    state.window_commands.clear();
    state.handler.handle_gui_reply(&data_reply(
        "big",
        &[("application/octet-stream", data.as_slice())],
    ));

    // The writer is stalled: nothing drains. The stream must stop, not drop.
    let mut progress = PacedProgress::Yielded;
    for _ in 0..10_000 {
        progress = state.handler.pump_paced_replies(PumpTrigger::Timer);
        if progress != PacedProgress::Yielded {
            break;
        }
    }
    assert_eq!(progress, PacedProgress::Blocked, "the queue is full");
    let stalled = queued.load(Ordering::Relaxed);
    assert!(stalled > 0 && stalled < TOTAL, "{stalled} bytes are queued");
    assert_eq!(state.handler.dropped_replies(), 0);

    // The writer wakes up and drains as the pump retries.
    let mut wire = Vec::new();
    for _ in 0..100_000 {
        while let Ok(PtyWrite::Write(bytes)) = rx.try_recv() {
            queued.fetch_sub(bytes.len(), Ordering::Relaxed);
            wire.extend(bytes);
        }
        if state.handler.pump_paced_replies(PumpTrigger::Timer) == PacedProgress::Idle {
            break;
        }
    }
    while let Ok(PtyWrite::Write(bytes)) = rx.try_recv() {
        wire.extend(bytes);
    }
    assert_eq!(state.handler.dropped_replies(), 0, "nothing was dropped");

    let text = String::from_utf8(wire).expect("ASCII");
    let packets: Vec<&str> = text
        .split("\x1b\\")
        .filter(|p| !p.is_empty())
        .map(|p| p.strip_prefix("\x1b]5522;").expect("an OSC 5522 packet"))
        .collect();
    assert_eq!(packets.first(), Some(&"type=read:status=OK:id=big"));
    assert_eq!(packets.last(), Some(&"type=read:status=DONE:id=big"));
    let mut received = Vec::new();
    let mut chunks = 0;
    for packet in &packets[1..packets.len() - 1] {
        let (head, payload) = packet.rsplit_once(';').expect("a payload");
        assert!(
            head.starts_with("type=read:status=DATA:id=big:mime="),
            "{head}"
        );
        let raw = decode(payload.as_bytes()).expect("base64");
        assert!(raw.len() <= KITTY_CLIPBOARD_DATA_CHUNK_BYTES);
        received.extend(raw);
        chunks += 1;
    }
    assert_eq!(chunks, TOTAL.div_ceil(KITTY_CLIPBOARD_DATA_CHUNK_BYTES));
    assert!(received == data, "every byte arrived, in order");
}

#[test]
fn an_error_reply_precedes_a_following_da1_reply_in_the_same_read_batch() {
    let mut rig = Rig::new(REFUSING);
    let mut input = osc("type=read:id=q1;.");
    input.extend_from_slice(b"\x1b[c");
    rig.feed(&input);
    let out = rig.out();
    let reply = read_reply("EPERM:id=q1");
    assert!(out.starts_with(&reply), "got {out:?}");
    assert!(out.len() > reply.len(), "the DA1 reply follows");
}

#[test]
fn a_read_with_nothing_to_disclose_is_streamed_before_a_following_da1_reply() {
    let mut rig = Rig::new(ASKING);
    let mut input = read_of(":id=q2", &["bad\u{1}name"]);
    input.extend_from_slice(b"\x1b[c");
    rig.feed(&input);
    let out = rig.out();
    let first = joined(&[read_reply("OK:id=q2"), read_reply("DONE:id=q2")]);
    assert!(out.starts_with(&first), "got {out:?}");
    assert!(out.len() > first.len(), "the DA1 reply follows");
}

#[test]
fn read_replies_are_s8c1t_framed() {
    let mut rig = Rig::new(REFUSING);
    rig.feed(b"\x1b G");
    rig.feed(&osc("type=read:id=s9;."));
    let mut expected = vec![0x9d];
    expected.extend_from_slice(b"5522;type=read:status=EPERM:id=s9");
    expected.push(0x9c);
    assert_eq!(rig.out(), expected);
}

#[test]
fn the_id_is_sanitised_in_read_replies() {
    let mut rig = Rig::new(REFUSING);
    rig.feed(&osc("type=read:id=a b!c\u{a0}d;."));
    assert_eq!(rig.out(), read_reply("EPERM:id=abcd"));
}

#[test]
fn a_read_leaves_a_write_in_flight_alone() {
    let mut rig = Rig::new(ASKING);
    rig.feed(&osc("type=write"));
    rig.feed(&wdata("text/plain", &encode(b"a")));
    rig.feed(&osc("type=read;."));
    assert_eq!(rig.read_commands().reads.len(), 1);
    rig.feed(&end());
    assert_eq!(single_write(&rig.writes()).entries, text(b"a"));
}

#[test]
fn nothing_of_a_read_request_is_shown_by_debug() {
    let mut rig = Rig::new(ASKING);
    rig.feed(&read_of(
        &credentials("NAMESECRET", "PWSECRET"),
        &["secret/type"],
    ));
    let commands = std::mem::take(&mut rig.state.window_commands);
    let shown = format!("{commands:?} {:?}", rig.state.handler);
    assert!(!shown.contains("PWSECRET"), "got {shown:.300}");
}

// ── paste events ────────────────────────────────────────────────────────────

/// What the GUI sends when the user pastes `names` from `location`.
fn paste_event(location: ClipboardLocation, names: &[&str]) -> GuiReply {
    GuiReply::KittyPasteEvent {
        location,
        listing: KittyMimeListing::new(names.iter().map(|n| (*n).to_owned()).collect()),
    }
}

/// The base64 password in the packets of a paste event, checked to be the same
/// in all three and to decode to 16 bytes.
fn event_password(out: &[u8]) -> String {
    let Ok(text) = String::from_utf8(out.to_vec()) else {
        panic!("a paste event is ASCII: {out:?}");
    };
    let packets: Vec<&str> = text.split("\x1b\\").filter(|p| !p.is_empty()).collect();
    assert_eq!(packets.len(), 3, "OK, DATA, DONE: {text:?}");
    let passwords: Vec<&str> = packets
        .iter()
        .map(|packet| {
            let Some((_, after)) = packet.split_once(":pw=") else {
                panic!("every packet has a pw: {packet:?}");
            };
            after.split(';').next().unwrap_or_default()
        })
        .collect();
    assert!(passwords.iter().all(|pw| *pw == passwords[0]), "{text:?}");
    let Ok(raw) = decode(passwords[0].as_bytes()) else {
        panic!("the password is base64: {text:?}");
    };
    assert_eq!(raw.len(), 16);
    passwords[0].to_owned()
}

/// A read of `text/plain` that carries `name` and the base64 password `pw`.
fn read_with_password(pw_b64: &str, name: &str, id: &str) -> Vec<u8> {
    read_of(
        &format!(":id={id}:name={}:pw={pw_b64}", encode(name.as_bytes())),
        &["text/plain"],
    )
}

fn paste_into(rig: &mut Rig, location: ClipboardLocation, names: &[&str]) -> String {
    rig.gui_answers(&paste_event(location, names));
    event_password(&rig.out())
}

#[test]
fn a_paste_event_is_three_unsolicited_packets_with_the_password_and_no_id() {
    let mut rig = Rig::new(ASKING);
    rig.feed(b"\x1b[?5522h");
    rig.gui_answers(&paste_event(
        ClipboardLocation::Clipboard,
        &["text/plain", "image/png"],
    ));
    let out = rig.out();
    let pw = event_password(&out);
    assert_eq!(
        out,
        format!(
            "\x1b]5522;type=read:status=OK:pw={pw}\x1b\\\
             \x1b]5522;type=read:status=DATA:mime=Lg==:pw={pw};dGV4dC9wbGFpbiBpbWFnZS9wbmcK\x1b\\\
             \x1b]5522;type=read:status=DONE:pw={pw}\x1b\\"
        )
        .into_bytes()
    );
}

#[test]
fn a_primary_paste_event_says_loc_primary_on_the_ok_packet_only() {
    let mut rig = Rig::new(ASKING);
    rig.feed(b"\x1b[?5522h");
    rig.gui_answers(&paste_event(ClipboardLocation::Primary, &["text/plain"]));
    let out = rig.out();
    let pw = event_password(&out);
    assert_eq!(
        out,
        format!(
            "\x1b]5522;type=read:status=OK:loc=primary:pw={pw}\x1b\\\
             \x1b]5522;type=read:status=DATA:mime=Lg==:pw={pw};dGV4dC9wbGFpbgo=\x1b\\\
             \x1b]5522;type=read:status=DONE:pw={pw}\x1b\\"
        )
        .into_bytes()
    );
}

#[test]
fn every_paste_gets_its_own_password() {
    let mut rig = Rig::new(ASKING);
    rig.feed(b"\x1b[?5522h");
    let first = paste_into(&mut rig, ClipboardLocation::Clipboard, &["text/plain"]);
    let second = paste_into(&mut rig, ClipboardLocation::Clipboard, &["text/plain"]);
    assert_ne!(first, second);
}

#[test]
fn a_paste_event_is_not_sent_unless_the_program_turned_the_mode_on() {
    let mut rig = Rig::new(ASKING);
    rig.gui_answers(&paste_event(ClipboardLocation::Clipboard, &["text/plain"]));
    assert_eq!(rig.out(), b"");

    rig.feed(b"\x1b[?5522h\x1b[?5522l");
    rig.gui_answers(&paste_event(ClipboardLocation::Clipboard, &["text/plain"]));
    assert_eq!(rig.out(), b"");
}

#[test]
fn a_read_with_the_password_and_a_name_is_served_without_a_prompt_once() {
    let mut rig = Rig::new(ASKING);
    rig.feed(b"\x1b[?5522h");
    let pw = paste_into(&mut rig, ClipboardLocation::Clipboard, &["text/plain"]);

    rig.feed(&read_with_password(&pw, "app", "r1"));
    let seen = rig.read_commands();
    assert!(seen.consents.is_empty(), "the paste was the user's consent");
    assert_eq!(seen.reads.len(), 1);
    assert_eq!(names_of(&seen.reads[0].2), vec!["text/plain".to_owned()]);
    rig.gui_answers(&data_reply("r1", &[("text/plain", b"hello")]));
    let _ = rig.out();

    rig.feed(&read_with_password(&pw, "app", "r2"));
    let seen = rig.read_commands();
    assert_eq!(seen.consents.len(), 1, "the password is used up: prompt");
    assert_eq!(seen.reads.len(), 0);
}

#[test]
fn a_password_does_not_serve_a_read_of_the_other_location() {
    let mut rig = Rig::new(ASKING);
    rig.feed(b"\x1b[?5522h");
    let pw = paste_into(&mut rig, ClipboardLocation::Clipboard, &["text/plain"]);

    rig.feed(&osc(&format!(
        "type=read:loc=primary:name={}:pw={pw};{}",
        encode(b"app"),
        encode(b"text/plain")
    )));
    let seen = rig.read_commands();
    assert_eq!(seen.consents.len(), 1, "a PRIMARY read prompts");
    assert_eq!(seen.reads.len(), 0);
    let _ = rig.answer_consent(seen.consents[0].0, ConsentDecision::Denied);
    let _ = rig.out();

    rig.feed(&read_with_password(&pw, "app", "r1"));
    assert!(
        rig.read_commands().consents.is_empty(),
        "the refused read did not use the password up"
    );
}

#[test]
fn a_password_without_a_name_prompts_and_is_kept() {
    let mut rig = Rig::new(ASKING);
    rig.feed(b"\x1b[?5522h");
    let pw = paste_into(&mut rig, ClipboardLocation::Clipboard, &["text/plain"]);

    rig.feed(&read_of(&format!(":pw={pw}"), &["text/plain"]));
    let seen = rig.read_commands();
    assert_eq!(seen.consents.len(), 1, "no name, no password: prompt");
    assert_eq!(seen.consents[0].2, SessionChoice::NotOffered);
    let _ = rig.answer_consent(seen.consents[0].0, ConsentDecision::Denied);
    let _ = rig.out();

    rig.feed(&read_with_password(&pw, "app", "r1"));
    assert!(
        rig.read_commands().consents.is_empty(),
        "still valid with a name"
    );
}

#[test]
fn the_listing_needs_no_password_and_does_not_use_it_up() {
    let mut rig = Rig::new(ASKING);
    rig.feed(b"\x1b[?5522h");
    let pw = paste_into(&mut rig, ClipboardLocation::Clipboard, &["text/plain"]);

    rig.feed(&osc(&format!(
        "type=read:name={}:pw={pw};.",
        encode(b"app")
    )));
    let seen = rig.read_commands();
    assert_eq!(seen.consents.len(), 0);
    assert_eq!(seen.reads.len(), 1);
    rig.gui_answers(&listing_reply("", &["text/plain"]));
    let _ = rig.out();

    rig.feed(&read_with_password(&pw, "app", "r1"));
    assert!(rig.read_commands().consents.is_empty(), "not used up");
}

#[test]
fn a_wrong_password_is_an_ordinary_prompted_read() {
    let mut rig = Rig::new(ASKING);
    rig.feed(b"\x1b[?5522h");
    let _ = paste_into(&mut rig, ClipboardLocation::Clipboard, &["text/plain"]);

    rig.feed(&read_with_password(&encode(&[7_u8; 16]), "app", "r1"));
    let seen = rig.read_commands();
    assert_eq!(seen.consents.len(), 1);
    let _ = rig.answer_consent(seen.consents[0].0, ConsentDecision::Denied);
    assert_eq!(rig.out(), read_reply("EPERM:id=r1"), "no error of its own");
}

#[test]
fn the_password_never_overrides_the_off_policy() {
    let mut rig = Rig::new(ASKING);
    rig.feed(b"\x1b[?5522h");
    let pw = paste_into(&mut rig, ClipboardLocation::Clipboard, &["text/plain"]);

    // The user switches reads off after the paste.
    rig.state.handler.set_host_capabilities(HostCapabilities {
        kitty_clipboard: REFUSING,
        ..HostCapabilities::default()
    });
    rig.feed(&read_with_password(&pw, "app", "r1"));
    assert_eq!(rig.out(), read_reply("EPERM:id=r1"));
    assert!(rig.read_commands().is_quiet());
}

#[test]
fn a_reset_forgets_the_password() {
    for reset in [&b"\x1bc"[..], &b"\x1b[!p"[..]] {
        let mut rig = Rig::new(ASKING);
        rig.feed(b"\x1b[?5522h");
        let pw = paste_into(&mut rig, ClipboardLocation::Clipboard, &["text/plain"]);
        rig.feed(reset);
        rig.feed(&read_with_password(&pw, "app", "r1"));
        assert_eq!(
            rig.read_commands().consents.len(),
            1,
            "the password did not survive {reset:?}"
        );
    }
}

#[test]
fn nothing_of_a_paste_event_is_shown_by_debug() {
    let mut rig = Rig::new(ASKING);
    rig.feed(b"\x1b[?5522h");
    let pw = paste_into(&mut rig, ClipboardLocation::Clipboard, &["secret/typename"]);
    let shown = format!("{:?}", rig.state.handler);
    assert!(!shown.contains(&pw), "got {shown:.300}");
    assert!(!shown.contains("secret"), "got {shown:.300}");
}

// ── review follow-ups: policy at the answer, per-location allow, mode off, held paste ──

#[test]
fn a_policy_switched_off_while_the_gui_has_the_read_withholds_the_answer() {
    let mut rig = Rig::new(ASKING);
    rig.feed(&osc("type=read:id=g1;."));
    assert_eq!(rig.read_commands().reads.len(), 1);
    rig.state.handler.set_host_capabilities(HostCapabilities {
        kitty_clipboard: REFUSING,
        ..HostCapabilities::default()
    });
    rig.gui_answers(&listing_reply("g1", &["text/plain"]));
    assert_eq!(rig.out(), read_reply("EPERM:id=g1"), "no data is sent");

    // The pane is idle again: the next read is not EBUSY.
    rig.state.handler.set_host_capabilities(HostCapabilities {
        kitty_clipboard: ASKING,
        ..HostCapabilities::default()
    });
    rig.feed(&osc("type=read:id=g2;."));
    assert_eq!(rig.read_commands().reads.len(), 1);
}

/// A read of `text/plain` from `location_meta` (`""` or `":loc=primary"`) with
/// the password `hunter2`, run to its prompt.
fn read_with_session_password(rig: &mut Rig, location_meta: &str) -> ReadCommands {
    rig.feed(&read_of(
        &format!("{location_meta}:id=s{}", credentials("app", "hunter2")),
        &["text/plain"],
    ));
    rig.read_commands()
}

#[test]
fn a_session_allow_is_for_the_location_the_prompt_named() {
    for (allowed, other) in [(":loc=clipboard", ":loc=primary"), (":loc=primary", "")] {
        let mut rig = Rig::new(ASKING);
        let seen = read_with_session_password(&mut rig, allowed);
        assert_eq!(seen.consents.len(), 1);
        let _ = rig.answer_consent(seen.consents[0].0, ConsentDecision::AllowedForSession);
        assert_eq!(rig.read_commands().reads.len(), 1);
        rig.gui_answers(&data_reply("s", &[("text/plain", b"x")]));
        let _ = rig.out();

        // The same location is silent.
        let again = read_with_session_password(&mut rig, allowed);
        assert!(again.consents.is_empty(), "{allowed}: no prompt again");
        assert_eq!(again.reads.len(), 1, "{allowed}");
        rig.gui_answers(&data_reply("s", &[("text/plain", b"x")]));
        let _ = rig.out();

        // The other location prompts, though the password is the same.
        let seen = read_with_session_password(&mut rig, other);
        assert_eq!(seen.consents.len(), 1, "{other} still prompts");
        assert!(seen.reads.is_empty(), "{other}");
    }
}

#[test]
fn turning_paste_events_off_drops_the_live_passwords() {
    for (what, off) in [
        ("CSI ? 5522 l", &b"\x1b[?5522l"[..]),
        // Saved while off, restored after the paste: off again.
        ("XTRESTORE", &b"\x1b[?5522r"[..]),
    ] {
        let mut rig = Rig::new(ASKING);
        rig.feed(b"\x1b[?5522s\x1b[?5522h");
        let pw = paste_into(&mut rig, ClipboardLocation::Clipboard, &["text/plain"]);
        rig.feed(off);
        let _ = rig.out();

        rig.feed(&read_with_password(&pw, "app", "r1"));
        let seen = rig.read_commands();
        assert_eq!(seen.consents.len(), 1, "{what}: the password is gone");
        assert!(seen.reads.is_empty(), "{what}");
    }
}

/// Start an `id`-less read whose answer is long enough that one pump does not
/// finish it, and return what the first pump wrote.
fn start_a_long_read_reply(rig: &mut Rig) -> Vec<u8> {
    let _ = ask_and_answer(rig, "", ConsentDecision::Allowed);
    assert_eq!(rig.read_commands().reads.len(), 1);
    let big = vec![b'A'; KITTY_CLIPBOARD_DATA_CHUNK_BYTES * 300];
    rig.gui_answers(&data_reply("", &[("text/plain", big.as_slice())]));
    assert!(
        rig.state.handler.time_until_paced_retry().is_some(),
        "the reply is still streaming"
    );
    rig.out()
}

/// Pump until the paced streams are idle, returning everything written.
fn pump_until_idle(rig: &mut Rig) -> Vec<u8> {
    rig.unblock_writer();
    let mut written = Vec::new();
    for _ in 0..200 {
        if rig.state.handler.time_until_paced_retry().is_none() {
            break;
        }
        let _ = rig.state.handler.pump_paced_replies(PumpTrigger::Timer);
        written.extend(rig.out());
    }
    assert!(rig.state.handler.time_until_paced_retry().is_none());
    written
}

/// The `OSC 5522` packet bodies of `bytes`, in order.
fn packets_of(bytes: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(bytes)
        .split("\x1b\\")
        .filter(|packet| !packet.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Walk the packets of `bytes` and check no packet lands inside a stream it
/// is not part of: a stream is `OK` .. `DONE`, a lone status (`EPERM`, `EBUSY`,
/// `ENOSYS`) is outside any. Returns what each packet was, in order: `S` for a
/// stream's `OK`, `P` for a paste event's `OK`, and the status name for a lone
/// status.
fn wire_shape(bytes: &[u8]) -> Vec<String> {
    let mut shape = Vec::new();
    let mut open = false;
    for packet in packets_of(bytes) {
        let status = packet
            .split(':')
            .find_map(|part| part.strip_prefix("status="))
            .map(|status| status.split(';').next().unwrap_or_default().to_owned())
            .unwrap_or_default();
        match status.as_str() {
            "OK" => {
                assert!(!open, "a stream starts inside another: {shape:?}");
                open = true;
                shape.push(if packet.contains(":pw=") { "P" } else { "S" }.to_owned());
            }
            "DATA" => assert!(open, "DATA outside a stream: {shape:?}"),
            "DONE" => {
                assert!(open, "DONE outside a stream: {shape:?}");
                open = false;
            }
            other => {
                assert!(!open, "{other} landed inside a stream: {shape:?}");
                shape.push(other.to_owned());
            }
        }
    }
    assert!(!open, "a stream never ended: {shape:?}");
    shape
}

fn set_policy(rig: &mut Rig, support: KittyClipboardSupport) {
    rig.state.handler.set_host_capabilities(HostCapabilities {
        kitty_clipboard: support,
        ..HostCapabilities::default()
    });
}

/// Start a paste event that is still streaming: the writer has no room, so it
/// stays running until [`pump_until_idle`] frees it.
fn start_a_long_paste_event(rig: &mut Rig) -> Vec<u8> {
    rig.block_writer();
    rig.gui_answers(&paste_event(ClipboardLocation::Clipboard, &["text/plain"]));
    assert!(
        rig.state.handler.time_until_paced_retry().is_some(),
        "the paste event is still streaming"
    );
    rig.out()
}

#[test]
fn a_paste_event_during_a_streaming_read_comes_after_its_done_with_its_packets_together() {
    let mut rig = Rig::new(ASKING);
    rig.feed(b"\x1b[?5522h");
    let first = start_a_long_read_reply(&mut rig);

    rig.gui_answers(&paste_event(ClipboardLocation::Clipboard, &["text/plain"]));
    let mut all = first;
    all.extend(rig.out());
    assert!(
        !String::from_utf8_lossy(&all).contains("pw="),
        "the event is held while the reply streams"
    );
    all.extend(pump_until_idle(&mut rig));

    let packets = packets_of(&all);
    let done = packets
        .iter()
        .position(|packet| packet.ends_with("status=DONE"))
        .unwrap_or_else(|| panic!("the read reply ends in DONE"));
    assert_eq!(
        packets.iter().filter(|p| p.contains(":pw=")).count(),
        3,
        "OK, DATA, DONE of the paste event"
    );
    assert_eq!(packets.len(), done + 1 + 3, "the event follows the DONE");
    assert!(
        packets[done + 1..]
            .iter()
            .all(|packet| packet.contains(":pw=")),
        "its packets are contiguous"
    );
    assert!(packets[done + 1].contains("status=OK"));
    assert!(packets[done + 2].contains("status=DATA"));
    assert!(packets[done + 3].contains("status=DONE"));
}

#[test]
fn a_newer_held_paste_event_replaces_the_older_and_only_its_password_works() {
    let mut rig = Rig::new(ASKING);
    rig.feed(b"\x1b[?5522h");
    let _ = start_a_long_read_reply(&mut rig);

    rig.gui_answers(&paste_event(ClipboardLocation::Clipboard, &["text/plain"]));
    rig.gui_answers(&paste_event(ClipboardLocation::Clipboard, &["image/png"]));
    let tail = pump_until_idle(&mut rig);

    let packets = packets_of(&tail);
    let events: Vec<&String> = packets.iter().filter(|p| p.contains(":pw=")).collect();
    assert_eq!(events.len(), 3, "one paste event, not two: {packets:?}");
    // The listing of the second paste: "image/png\n".
    assert!(
        events[1].ends_with(";aW1hZ2UvcG5nCg=="),
        "the newer listing: {:?}",
        events[1]
    );
    let Some((_, after)) = events[0].split_once(":pw=") else {
        panic!("the event carries a password: {:?}", events[0]);
    };
    let pw = after.split(';').next().unwrap_or_default().to_owned();
    rig.feed(&read_with_password(&pw, "app", "r1"));
    assert!(
        rig.read_commands().consents.is_empty(),
        "the released event's password is the live one"
    );
}

#[test]
fn turning_paste_events_off_drops_a_held_paste_event() {
    let mut rig = Rig::new(ASKING);
    rig.feed(b"\x1b[?5522h");
    let _ = start_a_long_read_reply(&mut rig);
    rig.gui_answers(&paste_event(ClipboardLocation::Clipboard, &["text/plain"]));
    rig.feed(b"\x1b[?5522l");
    let tail = pump_until_idle(&mut rig);
    assert!(
        !String::from_utf8_lossy(&tail).contains("pw="),
        "no paste event is sent after the mode went off"
    );
}

#[test]
fn a_read_answer_that_becomes_ready_while_a_paste_event_streams_waits_for_its_done() {
    let mut rig = Rig::new(ASKING);
    rig.feed(b"\x1b[?5522h");
    rig.feed(&osc("type=read;."));
    assert_eq!(rig.read_commands().reads.len(), 1);

    // A paste event the writer has no room for yet.
    let mut all = start_a_long_paste_event(&mut rig);

    // The GUI's answer to the read arrives meanwhile.
    rig.gui_answers(&listing_reply("", &["text/plain"]));
    all.extend(rig.out());
    all.extend(pump_until_idle(&mut rig));

    let packets = packets_of(&all);
    let first_read = packets
        .iter()
        .position(|p| !p.contains(":pw="))
        .unwrap_or_else(|| panic!("the read answer was sent, not dropped"));
    assert!(
        packets[..first_read].iter().all(|p| p.contains(":pw=")),
        "nothing of the read is inside the paste event"
    );
    assert!(packets[first_read - 1].contains("status=DONE"));
    assert_eq!(
        packets[first_read..],
        [
            "\x1b]5522;type=read:status=OK",
            "\x1b]5522;type=read:status=DATA:mime=Lg==;dGV4dC9wbGFpbgo=",
            "\x1b]5522;type=read:status=DONE",
        ],
        "the read answer's packets are contiguous after the paste event"
    );
}

#[test]
fn a_read_answer_held_for_a_paste_event_is_released_when_its_stream_is_cancelled() {
    use freminal_terminal_emulator::terminal_handler::{ProtocolOwner, RequestKey};

    let mut rig = Rig::new(ASKING);
    rig.feed(b"\x1b[?5522h");
    rig.feed(&osc("type=read:id=h1;."));
    assert_eq!(rig.read_commands().reads.len(), 1);

    let _ = start_a_long_paste_event(&mut rig);
    rig.gui_answers(&listing_reply("h1", &["text/plain"]));
    assert_eq!(rig.out().len(), 0, "the answer is held behind the event");

    // The paste event's stream is the first the pane allocated a key for. Its
    // being dropped without the pump finishing it must not strand the answer.
    rig.unblock_writer();
    rig.state
        .handler
        .cancel_paced_replies(ProtocolOwner::KittyClipboard(RequestKey::new(0)));
    let mut out = rig.out();
    out.extend(pump_until_idle(&mut rig));
    let text = String::from_utf8_lossy(&out);
    assert!(text.contains("status=OK:id=h1"), "{text:.200}");
    assert!(text.contains("status=DONE:id=h1"), "{text:.200}");
}

#[test]
fn a_second_paste_event_and_a_read_answer_during_a_paste_event_each_stream_whole_in_turn() {
    let mut rig = Rig::new(ASKING);
    rig.feed(b"\x1b[?5522h");
    rig.feed(&osc("type=read:id=h1;."));
    assert_eq!(rig.read_commands().reads.len(), 1);

    let mut all = start_a_long_paste_event(&mut rig);
    rig.gui_answers(&listing_reply("h1", &["text/plain"]));
    rig.gui_answers(&paste_event(ClipboardLocation::Clipboard, &["image/png"]));
    all.extend(rig.out());
    all.extend(pump_until_idle(&mut rig));

    assert_eq!(wire_shape(&all), ["P", "P", "S"]);
    let packets = packets_of(&all);
    assert!(
        packets
            .last()
            .is_some_and(|last| last.ends_with("status=DONE:id=h1")),
        "the read answer is last: {:?}",
        packets.last()
    );
    assert!(
        packets.iter().any(|p| p.ends_with(";aW1hZ2UvcG5nCg==")),
        "the second paste event's listing was sent"
    );
}

#[test]
fn read_statuses_that_come_due_during_a_paste_event_wait_for_its_done_in_order() {
    let mut rig = Rig::new(ASKING);
    rig.feed(b"\x1b[?5522h");
    let mut all = start_a_long_paste_event(&mut rig);

    set_policy(&mut rig, REFUSING);
    rig.feed(&osc("type=read:id=e1;."));
    set_policy(&mut rig, ASKING_WITHOUT_PRIMARY);
    rig.feed(&osc("type=read:loc=primary:id=n1;."));
    set_policy(&mut rig, ASKING);
    rig.feed(&osc("type=read:id=b1;."));
    rig.feed(&osc("type=read:id=b2;."));
    assert_eq!(rig.read_commands().reads.len(), 1, "b1 is in flight");
    all.extend(rig.out());
    all.extend(pump_until_idle(&mut rig));

    assert_eq!(wire_shape(&all), ["P", "EPERM", "ENOSYS", "EBUSY"]);
    let packets = packets_of(&all);
    let tail: Vec<&String> = packets.iter().rev().take(3).rev().collect();
    assert!(tail[0].ends_with("status=EPERM:id=e1"), "{tail:?}");
    assert!(tail[1].ends_with("status=ENOSYS:id=n1"), "{tail:?}");
    assert!(tail[2].ends_with("status=EBUSY:id=b2"), "{tail:?}");
}

#[test]
fn a_status_held_for_a_paste_event_is_written_when_its_stream_is_cancelled() {
    use freminal_terminal_emulator::terminal_handler::{ProtocolOwner, RequestKey};

    let mut rig = Rig::new(ASKING);
    rig.feed(b"\x1b[?5522h");
    let _ = start_a_long_paste_event(&mut rig);
    set_policy(&mut rig, REFUSING);
    rig.feed(&osc("type=read:id=e1;."));
    assert!(rig.out().is_empty(), "held behind the event");
    rig.unblock_writer();
    rig.state
        .handler
        .cancel_paced_replies(ProtocolOwner::KittyClipboard(RequestKey::new(0)));
    assert_eq!(rig.out(), read_reply("EPERM:id=e1"));
}

#[test]
fn a_policy_switched_off_after_an_answer_is_held_is_eperm_after_the_paste_event_with_no_data() {
    let mut rig = Rig::new(ASKING);
    rig.feed(b"\x1b[?5522h");
    rig.feed(&osc("type=read:id=h1;."));
    assert_eq!(rig.read_commands().reads.len(), 1);

    let mut all = start_a_long_paste_event(&mut rig);
    rig.gui_answers(&listing_reply("h1", &["application/x-held"]));
    set_policy(&mut rig, REFUSING);
    all.extend(rig.out());
    all.extend(pump_until_idle(&mut rig));

    assert_eq!(wire_shape(&all), ["P", "EPERM"]);
    let text = String::from_utf8_lossy(&all);
    assert!(text.ends_with("status=EPERM:id=h1\x1b\\"), "{text:.100}");
    assert!(
        !text.contains(&encode(b"application/x-held\n")),
        "no data of the read is sent"
    );
}

// ── statuses: queued, never dropped, after the stream in progress ──

/// The ids of the `EPERM` packets of `bytes`, in order.
fn eperm_ids(bytes: &[u8]) -> Vec<String> {
    packets_of(bytes)
        .iter()
        .filter_map(|packet| {
            packet
                .split_once("status=EPERM:id=")
                .map(|(_, id)| id.to_owned())
        })
        .collect()
}

/// Feed `count` reads, `e0`, `e1`, ..., that the refusing policy answers `EPERM`.
fn refused_reads(rig: &mut Rig, range: std::ops::Range<usize>) {
    set_policy(rig, REFUSING);
    for n in range {
        rig.feed(&osc(&format!("type=read:id=e{n};.")));
    }
}

#[test]
fn a_stalled_reader_gets_every_status_in_order_when_it_reads_again() {
    let mut rig = Rig::new(REFUSING);
    rig.block_writer();
    // Read statuses, a PTY-side write status and the GUI's write DONE.
    rig.feed(&osc("type=read:id=r1;."));
    rig.feed(&osc("type=write:id=w1:name=!!!"));
    rig.feed(&osc("type=read:id=r2;."));
    rig.gui_answers(&GuiReply::KittyClipboardWrite {
        tag: RequestTag::sanitise(b"w2"),
        status: KittyClipboardStatus::Done,
    });
    assert!(rig.out().is_empty(), "the reader is not reading");
    assert_eq!(rig.state.handler.dropped_replies(), 0);

    let all = pump_until_idle(&mut rig);
    let text = String::from_utf8_lossy(&all);
    assert_eq!(packets_of(&all).len(), 4, "{text:?}");
    let want = [
        "type=read:status=EPERM:id=r1",
        "type=write:status=EINVAL:id=w1",
        "type=read:status=EPERM:id=r2",
        "type=write:status=DONE:id=w2",
    ];
    let mut at = 0;
    for expected in want {
        let Some(found) = text[at..].find(expected) else {
            panic!("{expected} missing or out of order in {text:?}");
        };
        at += found + expected.len();
    }
}

#[test]
fn more_than_sixteen_statuses_during_a_stream_take_turns_with_it_each_written_once_in_order() {
    let mut rig = Rig::new(ASKING);
    rig.feed(b"\x1b[?5522h");
    let _ = start_a_long_paste_event(&mut rig);
    // Sixteen wait behind the stream; nothing is written.
    refused_reads(&mut rig, 0..16);
    assert!(rig.out().is_empty(), "sixteen wait");

    // The writer has room again; the seventeenth starts them at once.
    rig.unblock_writer();
    refused_reads(&mut rig, 16..17);
    let mut all = rig.out();
    refused_reads(&mut rig, 17..20);
    all.extend(rig.out());
    all.extend(pump_until_idle(&mut rig));
    let packets = packets_of(&all);
    let first_status = packets.iter().position(|p| p.contains("status=EPERM"));
    let stream_done = packets
        .iter()
        .position(|p| p.contains("status=DONE") && p.contains(":pw="));
    assert!(first_status.is_some(), "statuses were written");
    assert!(stream_done.is_some(), "the paste event finished");
    assert!(
        first_status < stream_done,
        "statuses started at the overflow, before the stream's DONE: {first_status:?} {stream_done:?}"
    );

    let ids = eperm_ids(&all);
    let want: Vec<String> = (0..20).map(|n| format!("e{n}")).collect();
    assert_eq!(ids, want, "each once, in order");
}

#[test]
fn a_status_during_a_stream_waits_for_its_end_even_when_an_earlier_overflow_started_the_source() {
    let mut rig = Rig::new(ASKING);
    let _ = ask_and_answer(&mut rig, "", ConsentDecision::Allowed);
    assert_eq!(rig.read_commands().reads.len(), 1);
    // A read answer far longer than the writer takes in one turn, with the
    // writer unable to take any of it yet.
    rig.block_writer();
    let big = vec![b'A'; KITTY_CLIPBOARD_DATA_CHUNK_BYTES * 3000];
    rig.gui_answers(&data_reply("", &[("text/plain", big.as_slice())]));
    // The seventeenth status overflows the bound: the source starts with all of
    // them and takes turns with the stream.
    refused_reads(&mut rig, 0..17);
    // With that source running, one more status arrives mid-stream.
    refused_reads(&mut rig, 17..18);
    let all = pump_until_idle(&mut rig);

    let packets = packets_of(&all);
    let stream_done = packets
        .iter()
        .position(|p| p.ends_with("status=DONE"))
        .unwrap_or_else(|| panic!("the read reply ends in DONE"));
    let late = packets
        .iter()
        .position(|p| p.contains(":id=e17"))
        .unwrap_or_else(|| panic!("the late status is delivered"));
    assert!(
        stream_done < late,
        "the late status follows the stream's DONE: {stream_done} {late}"
    );
    let ids: Vec<String> = packets
        .iter()
        .filter_map(|p| p.split_once(":id=e").map(|(_, n)| format!("e{n}")))
        .collect();
    let want: Vec<String> = (0..18).map(|n| format!("e{n}")).collect();
    assert_eq!(ids, want, "each once, in order");
}

#[test]
fn the_waiting_statuses_stay_within_the_bound_behind_a_stream() {
    let mut rig = Rig::new(ASKING);
    rig.feed(b"\x1b[?5522h");
    let _ = start_a_long_paste_event(&mut rig);
    refused_reads(&mut rig, 0..16);
    let shown = format!("{:?}", rig.state.handler);
    assert!(shown.contains("len: 16"), "{shown:.400}");
    assert!(!shown.contains("e15"), "no id is shown: {shown:.400}");
}

#[test]
fn exactly_the_cap_of_statuses_are_kept_and_delivered_and_the_next_is_dropped_and_counted() {
    let mut rig = Rig::new(REFUSING);
    rig.block_writer();
    refused_reads(&mut rig, 0..MAX_QUEUED_KITTY_CLIPBOARD_STATUSES);
    assert_eq!(rig.state.handler.dropped_replies(), 0, "all are kept");
    refused_reads(
        &mut rig,
        MAX_QUEUED_KITTY_CLIPBOARD_STATUSES..MAX_QUEUED_KITTY_CLIPBOARD_STATUSES + 1,
    );
    assert_eq!(rig.state.handler.dropped_replies(), 1, "one past the cap");

    let all = pump_until_idle(&mut rig);
    let ids = eperm_ids(&all);
    assert_eq!(ids.len(), MAX_QUEUED_KITTY_CLIPBOARD_STATUSES);
    assert_eq!(ids.first().map(String::as_str), Some("e0"));
    assert_eq!(ids.last().map(String::as_str), Some("e4095"));
}

#[test]
fn resets_the_mode_and_a_policy_change_lose_no_waiting_status() {
    for (what, bytes) in [
        ("RIS", &b"\x1bc"[..]),
        ("DECSTR", &b"\x1b[!p"[..]),
        ("CSI ? 5522 l", &b"\x1b[?5522l"[..]),
        ("nothing", &b""[..]),
    ] {
        let mut rig = Rig::new(ASKING);
        rig.feed(b"\x1b[?5522h");
        let _ = start_a_long_paste_event(&mut rig);
        refused_reads(&mut rig, 0..3);
        rig.feed(bytes);
        // A policy change while they wait.
        set_policy(&mut rig, ASKING);
        let all = pump_until_idle(&mut rig);
        assert_eq!(eperm_ids(&all), ["e0", "e1", "e2"], "{what}");
    }
}

/// A source that never has anything to send, to occupy a paced slot.
struct Idler;

impl PacedSource for Idler {
    fn next_chunk(&mut self, _out: &mut String) -> PacedStep {
        PacedStep::Waiting
    }
}

#[test]
fn a_status_with_no_paced_slot_free_is_kept_and_written_when_one_is() {
    let mut rig = Rig::new(REFUSING);
    for n in 0..freminal_terminal_emulator::terminal_handler::MAX_PACED_SOURCES {
        let owner = ProtocolOwner::FileTransfer(SessionKey::new(u64::try_from(n).unwrap_or(0)));
        assert_eq!(
            rig.state
                .handler
                .start_paced_replies(owner, Box::new(Idler)),
            PacedStart::Started
        );
    }
    rig.feed(&osc("type=read:id=e0;."));
    assert!(rig.out().is_empty(), "no slot to write it in yet");
    assert_eq!(rig.state.handler.dropped_replies(), 0, "kept, not dropped");

    rig.state
        .handler
        .cancel_paced_replies(ProtocolOwner::FileTransfer(SessionKey::new(0)));
    let mut all = rig.out();
    all.extend(pump_until_idle_ignoring_idlers(&mut rig));
    assert_eq!(eperm_ids(&all), ["e0"]);
}

/// Pump once; the idlers never finish, so the pump is not run to idle.
fn pump_until_idle_ignoring_idlers(rig: &mut Rig) -> Vec<u8> {
    let _ = rig.state.handler.pump_paced_replies(PumpTrigger::Timer);
    rig.out()
}

#[test]
fn a_read_after_a_status_in_flight_is_not_ebusy_and_its_answer_follows_the_status() {
    let mut rig = Rig::new(REFUSING);
    rig.block_writer();
    rig.feed(&osc("type=read:id=e0;."));
    set_policy(&mut rig, ASKING);
    rig.feed(&osc("type=read:id=n1;."));
    assert_eq!(rig.read_commands().reads.len(), 1, "served, not EBUSY");
    rig.gui_answers(&listing_reply("n1", &["text/plain"]));
    assert!(
        rig.out().is_empty(),
        "the status is still waiting to be read"
    );

    let all = pump_until_idle(&mut rig);
    assert_eq!(wire_shape(&all), ["EPERM", "S"]);
}

#[test]
fn a_read_with_no_usable_type_waits_for_the_statuses_being_written() {
    let mut rig = Rig::new(REFUSING);
    rig.block_writer();
    rig.feed(&osc("type=read:id=e0;."));
    set_policy(&mut rig, ASKING);
    // Not one usable name: answered `OK`, `DONE` without a prompt, but only
    // once the status in front of it is out.
    rig.feed(&read_of(":id=z1", &["bad\x01name"]));
    rig.feed(&osc("type=read:id=b1;."));
    assert!(rig.out().is_empty(), "the reader is not reading");

    let all = pump_until_idle(&mut rig);
    assert_eq!(wire_shape(&all), ["EPERM", "EBUSY", "S"]);
    let packets = packets_of(&all);
    assert!(packets[0].ends_with("status=EPERM:id=e0"), "{packets:?}");
    assert!(packets[1].ends_with("status=EBUSY:id=b1"), "{packets:?}");
}

#[test]
fn a_status_queued_behind_a_running_status_source_is_written_before_a_following_da1() {
    let mut rig = Rig::new(REFUSING);
    // The first status leaves the source running with a chunk staged.
    rig.block_writer();
    rig.feed(&osc("type=read:id=e0;."));
    assert!(rig.out().is_empty(), "the reader is not reading");
    rig.unblock_writer();

    let mut input = osc("type=read:id=e1;.");
    input.extend_from_slice(b"\x1b[c");
    rig.feed(&input);
    let out = rig.out();
    let text = String::from_utf8_lossy(&out);
    let second = text.find("status=EPERM:id=e1");
    let da1 = text.find("\x1b[?");
    assert!(second.is_some() && da1.is_some(), "{text:?}");
    assert!(
        second < da1,
        "the status comes before the DA1 reply: {text:?}"
    );
    assert!(
        text.find("status=EPERM:id=e0") < second,
        "in order: {text:?}"
    );
}
