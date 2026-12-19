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

use crossbeam_channel::Receiver;
use freminal_common::base64::encode;
use freminal_common::buffer_states::kitty_clipboard::{ClipboardLocation, RequestTag};
use freminal_common::buffer_states::window_manipulation::WindowManipulation;
use freminal_common::host_capabilities::{
    ClipboardMimeSupport, HostCapabilities, KittyClipboardSupport, PrimarySelection,
};
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::io::{GuiReply, KittyClipboardStatus};
use freminal_terminal_emulator::state::internal::TerminalState;
use freminal_terminal_emulator::terminal_handler::{
    MAX_KITTY_CLIPBOARD_WRITE_BYTES, MAX_KITTY_CLIPBOARD_WRITE_TYPES,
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
}

impl Rig {
    fn new(kitty_clipboard: KittyClipboardSupport) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut state = TerminalState::new(tx, None);
        state.handler.set_host_capabilities(HostCapabilities {
            kitty_clipboard,
            ..HostCapabilities::default()
        });
        Self { state, rx }
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.state.handle_incoming_data(bytes);
    }

    /// Every byte written to the PTY since the last call.
    fn out(&self) -> Vec<u8> {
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
        .write_gui_reply(&GuiReply::KittyClipboardWrite {
            tag: RequestTag::sanitise(b"abc"),
            status: KittyClipboardStatus::Done,
        });
    assert_eq!(rig.out(), reply_with_id("DONE", "abc"));
}

#[test]
fn done_without_an_id_carries_no_id() {
    let rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.state
        .handler
        .write_gui_reply(&GuiReply::KittyClipboardWrite {
            tag: None,
            status: KittyClipboardStatus::Done,
        });
    assert_eq!(rig.out(), reply("DONE"));
}

#[test]
fn every_status_has_its_protocol_name() {
    let rig = Rig::new(ANY_MIME_WITH_PRIMARY);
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
            .write_gui_reply(&GuiReply::KittyClipboardWrite { tag: None, status });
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
fn a_write_at_the_cap_is_accepted() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    write_of_size(&mut rig, MAX_KITTY_CLIPBOARD_WRITE_BYTES);
    assert_eq!(rig.out(), b"", "no error at the cap");
    rig.feed(&end());
    let commands = rig.writes();
    let [WindowManipulation::SetClipboardContent { data, .. }] = commands.as_slice() else {
        panic!("expected one write");
    };
    assert_eq!(data.total_bytes(), MAX_KITTY_CLIPBOARD_WRITE_BYTES);
}

#[test]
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

// ── Reset ───────────────────────────────────────────────────────────────────

#[test]
fn ris_drops_a_write_in_flight_without_a_reply() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write:id=r1"));
    rig.feed(&wdata("text/plain", &encode(b"gone")));
    rig.feed(b"\x1bc");
    let _ = rig.out();
    rig.feed(&wdata("text/plain", &encode(b"after")));
    rig.feed(&end());
    assert_eq!(rig.writes(), no_writes());
    assert_eq!(rig.out(), b"");
}

#[test]
fn decstr_keeps_a_write_in_flight_like_the_other_in_flight_transfers() {
    let mut rig = Rig::new(ANY_MIME_WITH_PRIMARY);
    rig.feed(&osc("type=write:id=r2"));
    rig.feed(&wdata("text/plain", &encode(b"ab")));
    rig.feed(b"\x1b[!p");
    rig.feed(&wdata("text/plain", &encode(b"cd")));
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
        .write_gui_reply(&GuiReply::KittyClipboardWrite {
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
