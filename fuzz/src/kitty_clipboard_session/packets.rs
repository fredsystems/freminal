// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The `OSC 5522` packets the harness sends, and the parser for the ones the emulator writes back.

use super::ops::{
    ALL_STATUSES, MimeShape, MimeSpec, NAME_MARKER, PW_MARKER, ReadSpec, WriteEnd, WriteSpec,
};
use crate::{ReplyViolation, check_reply_bytes, split_chunks};
use freminal_common::base64;
use freminal_common::buffer_states::kitty_clipboard::{ClipboardLocation, MAX_REQUEST_TAG_BYTES};
use freminal_terminal_emulator::io::KittyClipboardStatus;
use freminal_terminal_emulator::terminal_handler::KITTY_CLIPBOARD_DATA_CHUNK_BYTES;

/// One `OSC 5522` packet: `ESC ] 5522 ; metadata [; payload] ESC \`.
fn osc(metadata: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut out = b"\x1b]5522;".to_vec();
    out.extend_from_slice(metadata);
    if !payload.is_empty() {
        out.push(b';');
        out.extend_from_slice(payload);
    }
    out.extend_from_slice(b"\x1b\\");
    out
}

/// The metadata of a packet: `key=value` items joined by `:`.
#[derive(Default)]
struct Metadata(Vec<u8>);

impl Metadata {
    fn item(mut self, key: &str, value: &[u8]) -> Self {
        if !self.0.is_empty() {
            self.0.push(b':');
        }
        self.0.extend_from_slice(key.as_bytes());
        self.0.push(b'=');
        self.0.extend_from_slice(value);
        self
    }

    fn location(self, location: ClipboardLocation) -> Self {
        match location {
            ClipboardLocation::Clipboard => self,
            ClipboardLocation::Primary => self.item("loc", b"primary"),
        }
    }

    fn id(self, id: Option<&[u8]>) -> Self {
        match id {
            Some(id) => self.item("id", id),
            None => self,
        }
    }

    fn mime(self, name: &[u8]) -> Self {
        self.item("mime", base64::encode(name).as_bytes())
    }

    fn secret(self, key: &str, value: Option<&[u8]>) -> Self {
        match value {
            Some(value) => self.item(key, base64::encode(value).as_bytes()),
            None => self,
        }
    }
}

/// The opening packet of a write: `type=write`, with `loc=primary` for PRIMARY.
#[must_use]
pub(super) fn write_open_packet(location: ClipboardLocation, id: Option<&[u8]>) -> Vec<u8> {
    osc(
        &Metadata::default()
            .item("type", b"write")
            .location(location)
            .id(id)
            .0,
        b"",
    )
}

/// A `wdata` packet: one chunk of the base64 data of the type `mime`.
#[must_use]
pub(super) fn wdata_packet(mime: &[u8], chunk: &[u8], id: Option<&[u8]>) -> Vec<u8> {
    osc(
        &Metadata::default()
            .item("type", b"wdata")
            .mime(mime)
            .id(id)
            .0,
        chunk,
    )
}

/// A `walias` packet: the aliases (a space-separated list, as base64) of the
/// type `target`.
#[must_use]
pub(super) fn walias_packet(target: &[u8], aliases: &[Vec<u8>], id: Option<&[u8]>) -> Vec<u8> {
    osc(
        &Metadata::default()
            .item("type", b"walias")
            .mime(target)
            .id(id)
            .0,
        base64::encode(&aliases.join(&b' ')).as_bytes(),
    )
}

/// The packet that ends a write: `type=wdata` with no type and no data.
#[must_use]
pub(super) fn write_end_packet(id: Option<&[u8]>) -> Vec<u8> {
    osc(&Metadata::default().item("type", b"wdata").id(id).0, b"")
}

/// A read of `names` (joined by spaces, base64), with an optional `name` and
/// `pw`.
#[must_use]
pub(super) fn read_packet(
    location: ClipboardLocation,
    id: Option<&[u8]>,
    names: &[Vec<u8>],
    name: Option<&[u8]>,
    pw: Option<&[u8]>,
) -> Vec<u8> {
    osc(
        &Metadata::default()
            .item("type", b"read")
            .location(location)
            .id(id)
            .secret("name", name)
            .secret("pw", pw)
            .0,
        base64::encode(&names.join(&b' ')).as_bytes(),
    )
}

/// A request for the list of types: the payload is `.` as base64.
#[must_use]
pub(super) fn list_packet(location: ClipboardLocation, id: Option<&[u8]>) -> Vec<u8> {
    osc(
        &Metadata::default()
            .item("type", b"read")
            .location(location)
            .id(id)
            .0,
        base64::encode(b".").as_bytes(),
    )
}

/// The bytes of a whole write, exactly as a program would send them.
///
/// The data of each type is base64 and is cut into `wdata` chunks at offsets
/// the split seed picks (rarely a multiple of 4). A type with no data is one
/// `wdata` with an empty payload.
#[must_use]
pub(super) fn write_bytes(spec: &WriteSpec, id: Option<&[u8]>) -> Vec<u8> {
    let every_packet = spec.split_seed & 1 == 1;
    let aliases_first = spec.split_seed & 2 == 2;
    let packet_id = if every_packet { id } else { None };
    let mut out = write_open_packet(spec.location, id);
    let alias_packets = |out: &mut Vec<u8>| {
        for alias in &spec.aliases {
            let target = spec
                .entries
                .get(usize::from(alias.target) % spec.entries.len().max(1))
                .map_or_else(
                    || {
                        MimeSpec {
                            shape: MimeShape::Marked,
                            tail: alias.target,
                        }
                        .name_bytes()
                    },
                    |entry| entry.mime.name_bytes(),
                );
            let names: Vec<Vec<u8>> = alias.aliases.iter().map(|m| m.name_bytes()).collect();
            out.extend(walias_packet(&target, &names, packet_id));
        }
    };
    if aliases_first {
        alias_packets(&mut out);
    }
    for (index, entry) in spec.entries.iter().enumerate() {
        let mime = entry.mime.name_bytes();
        let text = base64::encode(&entry.data.to_bytes());
        // Every packet repeats the framing, so a data item cut into
        // single-byte pieces would cost the emulator fifty times its own size
        // for no extra boundary coverage past the first few hundred bytes.
        let scale = (text.len() / 128).clamp(1, 900);
        let seed = spec
            .split_seed
            .wrapping_add(u8::try_from(index % 251).unwrap_or(0));
        let chunks = split_chunks(seed, scale, text.as_bytes());
        if chunks.is_empty() {
            out.extend(wdata_packet(&mime, b"", packet_id));
        }
        for chunk in chunks {
            out.extend(wdata_packet(&mime, chunk, packet_id));
        }
    }
    if !aliases_first {
        alias_packets(&mut out);
    }
    match spec.end {
        WriteEnd::Complete => out.extend(write_end_packet(packet_id)),
        WriteEnd::BadBase64 => {
            let mime = spec
                .entries
                .first()
                .map_or_else(|| b"text/plain".to_vec(), |entry| entry.mime.name_bytes());
            out.extend(wdata_packet(&mime, b"!!!!", packet_id));
        }
        WriteEnd::Cancelled(cancel) => {
            // The end packet is started and never finished.
            out.extend_from_slice(b"\x1b]5522;type=wdata");
            out.push(cancel.byte());
        }
        WriteEnd::StopEarly => {}
    }
    out
}

/// The bytes of a read of types.
#[must_use]
pub(super) fn read_bytes(spec: &ReadSpec, id: Option<&[u8]>) -> Vec<u8> {
    let names: Vec<Vec<u8>> = spec.types.iter().map(|m| m.name_bytes()).collect();
    read_packet(
        spec.location,
        id,
        &names,
        spec.name.bytes(NAME_MARKER).as_deref(),
        spec.pw.bytes(PW_MARKER).as_deref(),
    )
}

/// Whether a read of `names` is valid: its payload decodes to at least one
/// non-blank name. An invalid read is ignored, with no reply.
#[must_use]
pub(super) fn read_is_valid(names: &[Vec<u8>]) -> bool {
    names
        .join(&b' ')
        .split(u8::is_ascii_whitespace)
        .any(|token| !token.is_empty())
}

/// Which half of the protocol a packet belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RequestKind {
    /// `type=read`.
    Read,
    /// `type=write`.
    Write,
}

/// The `status` of a packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WireStatus {
    /// `OK`: a read is served.
    Ok,
    /// `DATA`: a chunk of a type.
    Data,
    /// `DONE` or an error code.
    Final(KittyClipboardStatus),
}

/// A packet the emulator wrote, as far as the oracles need it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WirePacket {
    /// Read or write.
    pub kind: RequestKind,
    /// The status.
    pub status: WireStatus,
    /// `loc=primary` was present.
    pub location: ClipboardLocation,
    /// The `id`, as echoed.
    pub id: Option<String>,
    /// The decoded password of a paste event.
    pub password: Option<Vec<u8>>,
    /// The base64 text of the password, as written.
    pub password_text: Option<String>,
}

/// Why a written reply is not well formed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FramingFault {
    /// The generic reply rules (`check_reply_bytes`).
    Reply(ReplyViolation),
    /// An `OSC 5522` packet not ended by ST.
    Terminator,
    /// A metadata item without `=`.
    Item,
    /// A key the layout does not have.
    UnknownKey,
    /// Keys out of the documented order, or repeated.
    KeyOrder,
    /// `type` is neither `read` nor `write`.
    Type,
    /// `status` is missing or not one the protocol has.
    Status,
    /// A key on a packet where the layout has none (`loc` off an `OK`, `mime`
    /// off a `DATA`, `pw` on a write, a payload off a `DATA`).
    KeyNotAllowed,
    /// An `id` with a character outside `[a-zA-Z0-9-_+.]`, or too long.
    Id,
    /// `mime` or `pw` is not strictly padded base64.
    Base64Value,
    /// The payload is not strictly padded base64.
    Payload,
    /// A chunk carries more than 4096 raw bytes.
    ChunkTooLong,
    /// A `DATA` packet without `mime`.
    MissingMime,
}

const fn is_tag_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'+' | b'.')
}

fn parse_status(text: &str) -> Option<WireStatus> {
    match text {
        "OK" => Some(WireStatus::Ok),
        "DATA" => Some(WireStatus::Data),
        other => ALL_STATUSES
            .iter()
            .copied()
            .find(|status| status.as_str() == other)
            .map(WireStatus::Final),
    }
}

/// The position of a key in the documented layout (`type`, `status`, `loc`,
/// `id`, `mime`, `pw`).
fn key_rank(key: &str) -> Option<usize> {
    ["type", "status", "loc", "id", "mime", "pw"]
        .iter()
        .position(|candidate| *candidate == key)
}

/// The body of an `OSC 5522` reply, and whether `reply` is one.
pub(super) fn osc5522_body(reply: &[u8]) -> Option<&[u8]> {
    reply
        .strip_prefix(b"\x1b]5522;")
        .or_else(|| reply.strip_prefix(&[0x9d])?.strip_prefix(b"5522;"))
}

/// The items of a packet's metadata, in order, each as `(key, value)`.
fn metadata_items(metadata: &str) -> Result<Vec<(&str, &str)>, FramingFault> {
    metadata
        .split(':')
        .map(|item| item.split_once('=').ok_or(FramingFault::Item))
        .collect()
}

/// Parse one written `OSC 5522` packet strictly.
///
/// # Errors
/// The first way the packet departs from the layout the handler documents.
pub(super) fn parse_packet(reply: &[u8]) -> Result<WirePacket, FramingFault> {
    check_reply_bytes(reply).map_err(FramingFault::Reply)?;
    let rest = osc5522_body(reply).ok_or(FramingFault::Terminator)?;
    let body = rest
        .strip_suffix(b"\x1b\\")
        .or_else(|| rest.strip_suffix(&[0x9c]))
        .ok_or(FramingFault::Terminator)?;
    let text = std::str::from_utf8(body).map_err(|_| FramingFault::Item)?;
    let (metadata, payload) = text.split_once(';').unwrap_or((text, ""));
    let items = metadata_items(metadata)?;

    let mut last_rank = None;
    for (key, _) in &items {
        let rank = key_rank(key).ok_or(FramingFault::UnknownKey)?;
        if last_rank.is_some_and(|last| rank <= last) {
            return Err(FramingFault::KeyOrder);
        }
        last_rank = Some(rank);
    }
    let get = |wanted: &str| {
        items
            .iter()
            .find(|(key, _)| *key == wanted)
            .map(|(_, v)| *v)
    };

    let kind = match get("type") {
        Some("read") => RequestKind::Read,
        Some("write") => RequestKind::Write,
        _ => return Err(FramingFault::Type),
    };
    let status = get("status")
        .and_then(parse_status)
        .ok_or(FramingFault::Status)?;
    let location = match get("loc") {
        Some("primary") => ClipboardLocation::Primary,
        Some(_) => return Err(FramingFault::KeyNotAllowed),
        None => ClipboardLocation::Clipboard,
    };
    check_layout(kind, status, &items, payload)?;
    let id = match get("id") {
        Some(id) if id.len() > MAX_REQUEST_TAG_BYTES || !id.bytes().all(is_tag_char) => {
            return Err(FramingFault::Id);
        }
        Some(id) => Some(id.to_owned()),
        None => None,
    };
    if status == WireStatus::Data {
        let mime = get("mime").ok_or(FramingFault::MissingMime)?;
        base64::decode_strict(mime.as_bytes()).map_err(|_| FramingFault::Base64Value)?;
        let raw = base64::decode_strict(payload.as_bytes()).map_err(|_| FramingFault::Payload)?;
        if raw.len() > KITTY_CLIPBOARD_DATA_CHUNK_BYTES {
            return Err(FramingFault::ChunkTooLong);
        }
    }
    let password_text = get("pw").map(str::to_owned);
    let password = match get("pw") {
        Some(pw) => {
            Some(base64::decode_strict(pw.as_bytes()).map_err(|_| FramingFault::Base64Value)?)
        }
        None => None,
    };
    Ok(WirePacket {
        kind,
        status,
        location,
        id,
        password,
        password_text,
    })
}

/// The keys each kind of packet may carry: `loc` only on a read `OK`, `mime`
/// only on a `DATA`, `pw` only on a read, a payload only on a `DATA`, and a
/// write has only `DONE` or an error.
fn check_layout(
    kind: RequestKind,
    status: WireStatus,
    items: &[(&str, &str)],
    payload: &str,
) -> Result<(), FramingFault> {
    let has = |wanted: &str| items.iter().any(|(key, _)| *key == wanted);
    let write_with_stream_status =
        kind == RequestKind::Write && matches!(status, WireStatus::Ok | WireStatus::Data);
    let stray_loc = has("loc") && (kind == RequestKind::Write || status != WireStatus::Ok);
    let stray_mime = has("mime") && status != WireStatus::Data;
    let stray_pw = has("pw") && kind == RequestKind::Write;
    let stray_payload = !payload.is_empty() && status != WireStatus::Data;
    if write_with_stream_status || stray_loc || stray_mime || stray_pw || stray_payload {
        return Err(FramingFault::KeyNotAllowed);
    }
    Ok(())
}

/// The `Ps` of a `CSI ? 5522 ; Ps $ y` reply (DECRPM).
pub(super) fn parse_mode_reply(reply: &[u8]) -> Option<u8> {
    let rest = reply
        .strip_prefix(b"\x1b[?5522;")
        .or_else(|| reply.strip_prefix(&[0x9b])?.strip_prefix(b"?5522;"))?;
    let digits = rest.strip_suffix(b"$y")?;
    std::str::from_utf8(digits).ok()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::super::ops::{
        CancelByte, DATA_MARKER, DataSpec, EntrySpec, MarkerUse, SecretSpec, TagShape, TagSpec,
    };
    use super::super::test_support::{plain_text, write_spec};
    use super::*;

    #[test]
    fn a_packet_ends_with_a_string_terminator_and_a_bel_ending_is_rejected() {
        // The stream's replies end with ST whatever ended the request, so the
        // generic OSC framing check's tolerance of BEL must not reach here.
        for ok in [
            &b"\x1b]5522;type=read:status=DONE\x1b\\"[..],
            b"\x9d5522;type=read:status=DONE\x9c",
        ] {
            assert!(parse_packet(ok).is_ok(), "{ok:?}");
        }
        for bel in [
            &b"\x1b]5522;type=read:status=DONE\x07"[..],
            b"\x9d5522;type=read:status=DONE\x07",
        ] {
            assert_eq!(
                parse_packet(bel).err(),
                Some(FramingFault::Terminator),
                "{bel:?}"
            );
        }
    }

    #[test]
    fn the_read_example_of_the_specification_is_built_byte_for_byte() {
        let names = [b"text/plain".to_vec(), b"image/png".to_vec()];
        assert_eq!(
            read_packet(ClipboardLocation::Clipboard, None, &names, None, None),
            b"\x1b]5522;type=read;dGV4dC9wbGFpbiBpbWFnZS9wbmc=\x1b\\"
        );
        assert_eq!(
            read_packet(
                ClipboardLocation::Primary,
                Some(b"a1"),
                &names[..1],
                None,
                None
            ),
            b"\x1b]5522;type=read:loc=primary:id=a1;dGV4dC9wbGFpbg==\x1b\\"
        );
    }

    #[test]
    fn the_listing_request_payload_is_a_period_in_base64() {
        assert_eq!(
            list_packet(ClipboardLocation::Clipboard, None),
            b"\x1b]5522;type=read;Lg==\x1b\\"
        );
    }

    #[test]
    fn the_credentials_of_a_read_are_base64_after_the_id() {
        let packet = read_packet(
            ClipboardLocation::Clipboard,
            Some(b"i"),
            &[b"text/plain".to_vec()],
            Some(b"hello"),
            Some(b"hello"),
        );
        assert_eq!(
            packet,
            b"\x1b]5522;type=read:id=i:name=aGVsbG8=:pw=aGVsbG8=;dGV4dC9wbGFpbg==\x1b\\"
        );
    }

    #[test]
    fn the_write_example_of_the_specification_is_built_byte_for_byte() {
        let spec = WriteSpec {
            tag: TagSpec {
                shape: TagShape::Absent,
                pad: 0,
            },
            location: ClipboardLocation::Clipboard,
            entries: vec![EntrySpec {
                mime: plain_text(),
                data: DataSpec {
                    marker: MarkerUse::Unmarked,
                    fuzz: b"hello".to_vec(),
                    repeat: 1,
                },
            }],
            aliases: Vec::new(),
            // One chunk: the largest seed gives the longest chunks.
            split_seed: 0xfc,
            end: WriteEnd::Complete,
        };
        let bytes = write_bytes(&spec, None);
        let text = String::from_utf8_lossy(&bytes).into_owned();
        assert_eq!(
            text,
            "\x1b]5522;type=write\x1b\\\
             \x1b]5522;type=wdata:mime=dGV4dC9wbGFpbg==;aGVsbG8=\x1b\\\
             \x1b]5522;type=wdata\x1b\\"
        );
    }

    #[test]
    fn a_primary_write_names_its_location_on_the_opening_packet_only() {
        assert_eq!(
            write_open_packet(ClipboardLocation::Primary, Some(b"w")),
            b"\x1b]5522;type=write:loc=primary:id=w\x1b\\"
        );
        assert_eq!(
            wdata_packet(b"text/plain", b"AA==", Some(b"w")),
            b"\x1b]5522;type=wdata:mime=dGV4dC9wbGFpbg==:id=w;AA==\x1b\\"
        );
    }

    #[test]
    fn an_alias_packet_lists_the_aliases_as_space_separated_base64() {
        assert_eq!(
            walias_packet(
                b"text/plain",
                &[b"text/x-a".to_vec(), b"text/x-b".to_vec()],
                None
            ),
            b"\x1b]5522;type=walias:mime=dGV4dC9wbGFpbg==;dGV4dC94LWEgdGV4dC94LWI=\x1b\\"
        );
    }

    #[test]
    fn a_write_ends_in_the_way_its_spec_says() {
        let complete = write_bytes(&write_spec(WriteEnd::Complete), None);
        assert!(complete.ends_with(b"\x1b]5522;type=wdata\x1b\\"));
        let bad = write_bytes(&write_spec(WriteEnd::BadBase64), None);
        assert!(bad.ends_with(b";!!!!\x1b\\"));
        let can = write_bytes(&write_spec(WriteEnd::Cancelled(CancelByte::Can)), None);
        assert!(can.ends_with(b"\x1b]5522;type=wdata\x18"));
        let sub = write_bytes(&write_spec(WriteEnd::Cancelled(CancelByte::Sub)), None);
        assert!(sub.ends_with(b"\x1b]5522;type=wdata\x1a"));
        let early = write_bytes(&write_spec(WriteEnd::StopEarly), None);
        assert!(!early.ends_with(b"\x1b]5522;type=wdata\x1b\\"));
    }

    #[test]
    fn the_data_is_split_at_offsets_that_are_not_multiples_of_four() {
        let spec = WriteSpec {
            entries: vec![EntrySpec {
                mime: plain_text(),
                data: DataSpec {
                    marker: MarkerUse::Marked,
                    fuzz: vec![7; 30],
                    repeat: 40,
                },
            }],
            split_seed: 0x41,
            ..write_spec(WriteEnd::Complete)
        };
        let bytes = write_bytes(&spec, None);
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let mut sizes = Vec::new();
        let mut joined = String::new();
        for packet in text
            .split("\x1b\\")
            .filter(|p| p.contains("type=wdata:mime="))
        {
            let payload = packet
                .split_once(';')
                .and_then(|(_, rest)| rest.split_once(';'));
            let chunk = payload.map_or("", |(_, chunk)| chunk);
            sizes.push(chunk.len());
            joined.push_str(chunk);
        }
        assert!(sizes.len() > 3, "{sizes:?}");
        assert!(sizes.iter().any(|size| size % 4 != 0), "{sizes:?}");
        assert_eq!(
            base64::decode_strict(joined.as_bytes()).map(|d| d.len()),
            Ok(spec.entries[0].data.len()),
            "the chunks rejoin into the whole payload"
        );
    }

    #[test]
    fn a_type_with_no_data_is_one_empty_chunk() {
        let spec = WriteSpec {
            entries: vec![EntrySpec {
                mime: plain_text(),
                data: DataSpec {
                    marker: MarkerUse::Unmarked,
                    fuzz: Vec::new(),
                    repeat: 1,
                },
            }],
            ..write_spec(WriteEnd::Complete)
        };
        assert_eq!(
            write_bytes(&spec, None),
            [
                &b"\x1b]5522;type=write\x1b\\"[..],
                b"\x1b]5522;type=wdata:mime=dGV4dC9wbGFpbg==\x1b\\",
                b"\x1b]5522;type=wdata\x1b\\",
            ]
            .concat()
        );
    }

    #[test]
    fn an_id_repeats_on_every_packet_only_when_the_seed_says_so() {
        let mut spec = write_spec(WriteEnd::Complete);
        spec.split_seed = 0;
        let first = write_bytes(&spec, Some(b"w"));
        assert_eq!(String::from_utf8_lossy(&first).matches("id=w").count(), 1);
        spec.split_seed = 1;
        let all = write_bytes(&spec, Some(b"w"));
        assert!(String::from_utf8_lossy(&all).matches("id=w").count() > 1);
    }

    #[test]
    fn tag_shapes_put_the_unique_text_on_the_wire_and_in_the_echo() {
        let shape = |shape, pad| TagSpec { shape, pad };
        assert_eq!(shape(TagShape::Absent, 0).wire_bytes("U1"), None);
        assert_eq!(
            shape(TagShape::Plain, 0).echoed("U1").as_deref(),
            Some("U1")
        );
        let noisy = shape(TagShape::Noisy, 3);
        let wire = noisy.wire_bytes("Zq7-12").unwrap_or_default();
        assert!(wire.len() > "Zq7-12".len());
        assert_eq!(noisy.echoed("Zq7-12").as_deref(), Some("Zq7-12"));
        let long = shape(TagShape::Long, 9);
        assert_eq!(
            long.echoed("U1").map(|tag| tag.len()),
            Some(MAX_REQUEST_TAG_BYTES)
        );
        assert!(long.echoed("U1").is_some_and(|tag| tag.starts_with("U1a")));
        let junk = shape(TagShape::JunkOnly, 200);
        assert!(junk.wire_bytes("U1").is_some());
        assert_eq!(junk.echoed("U1"), None);
    }

    #[test]
    fn mime_shapes_have_the_properties_their_names_promise() {
        let name = |shape| MimeSpec { shape, tail: 5 }.name_bytes();
        assert_eq!(name(MimeShape::Marked), b"text/x-fuzz-mime-7f3a-5");
        assert_eq!(name(MimeShape::TextPlain), b"text/plain");
        assert_eq!(name(MimeShape::Utf8String), b"UTF8_STRING");
        assert_eq!(name(MimeShape::Png), b"image/png");
        assert!(name(MimeShape::WithSpace).contains(&b' '));
        assert!(name(MimeShape::TooLong).len() > 256);
        assert_eq!(name(MimeShape::Empty).len(), 0);
        assert!(name(MimeShape::Control).contains(&0x01));
    }

    #[test]
    fn data_is_a_marked_unit_repeated() {
        let data = DataSpec {
            marker: MarkerUse::Marked,
            fuzz: vec![1, 2],
            repeat: 3,
        };
        assert_eq!(data.len(), 3 * (DATA_MARKER.len() + 2));
        assert_eq!(data.to_bytes().len(), data.len());
        assert!(data.to_bytes().starts_with(DATA_MARKER));
        let empty = DataSpec {
            marker: MarkerUse::Unmarked,
            fuzz: Vec::new(),
            repeat: 5,
        };
        assert!(empty.is_empty() && empty.to_bytes().is_empty());
    }

    #[test]
    fn secrets_carry_their_marker_only_when_marked() {
        assert_eq!(SecretSpec::Absent.bytes(PW_MARKER), None);
        assert_eq!(SecretSpec::Empty.bytes(PW_MARKER), Some(Vec::new()));
        assert_eq!(
            SecretSpec::Marked(b"xy".to_vec()).bytes(PW_MARKER),
            Some([PW_MARKER, b"xy"].concat())
        );
    }

    #[test]
    fn a_read_is_valid_only_when_it_names_something() {
        assert!(read_is_valid(&[b"text/plain".to_vec()]));
        assert!(!read_is_valid(&[]));
        assert!(!read_is_valid(&[Vec::new()]));
        assert!(!read_is_valid(&[b" ".to_vec(), Vec::new()]));
        // A name too long to use still names something: the read is answered.
        assert!(read_is_valid(&[MimeSpec {
            shape: MimeShape::TooLong,
            tail: 0
        }
        .name_bytes()]));
    }

    // ----- wire parsing ----------------------------------------------------

    #[test]
    fn the_packets_a_read_answer_is_made_of_parse() {
        let ok = parse_packet(b"\x1b]5522;type=read:status=OK:loc=primary:id=a\x1b\\").unwrap();
        assert_eq!(ok.status, WireStatus::Ok);
        assert_eq!(ok.location, ClipboardLocation::Primary);
        assert_eq!(ok.id.as_deref(), Some("a"));
        let data = parse_packet(
            b"\x1b]5522;type=read:status=DATA:id=a:mime=dGV4dC9wbGFpbg==;aGVsbG8=\x1b\\",
        )
        .unwrap();
        assert_eq!(data.status, WireStatus::Data);
        let fin = parse_packet(b"\x1b]5522;type=read:status=DONE:id=a\x1b\\").unwrap();
        assert_eq!(fin.status, WireStatus::Final(KittyClipboardStatus::Done));
        let write = parse_packet(b"\x1b]5522;type=write:status=EFBIG\x1b\\").unwrap();
        assert_eq!(write.kind, RequestKind::Write);
        assert_eq!(write.id, None);
        // 8-bit framing.
        assert!(parse_packet(b"\x9d5522;type=write:status=DONE\x9c").is_ok());
    }

    #[test]
    fn a_paste_event_carries_a_password_and_no_id() {
        let packet =
            parse_packet(b"\x1b]5522;type=read:status=OK:pw=AAECAwQFBgcICQoLDA0ODw==\x1b\\")
                .unwrap();
        assert_eq!(packet.id, None);
        assert_eq!(packet.password.as_deref().map(<[u8]>::len), Some(16));
    }

    #[test]
    fn each_way_a_packet_can_depart_from_the_layout_is_named() {
        let fault = |packet: &[u8]| parse_packet(packet).err();
        assert_eq!(
            fault(b"\x1b]5522;type=read:status=DONE:id=a"),
            Some(FramingFault::Reply(ReplyViolation::Unterminated))
        );
        assert_eq!(
            fault(b"\x1b]5522;type=read:status=DONE:id\x1b\\"),
            Some(FramingFault::Item)
        );
        assert_eq!(
            fault(b"\x1b]5522;type=read:status=DONE:bogus=1\x1b\\"),
            Some(FramingFault::UnknownKey)
        );
        assert_eq!(
            fault(b"\x1b]5522;status=DONE:type=read\x1b\\"),
            Some(FramingFault::KeyOrder)
        );
        assert_eq!(
            fault(b"\x1b]5522;type=copy:status=DONE\x1b\\"),
            Some(FramingFault::Type)
        );
        assert_eq!(
            fault(b"\x1b]5522;type=read:status=MAYBE\x1b\\"),
            Some(FramingFault::Status)
        );
        assert_eq!(
            fault(b"\x1b]5522;type=read:status=DONE:loc=primary\x1b\\"),
            Some(FramingFault::KeyNotAllowed)
        );
        assert_eq!(
            fault(b"\x1b]5522;type=write:status=DONE:id=a b\x1b\\"),
            Some(FramingFault::Id)
        );
        assert_eq!(
            fault(b"\x1b]5522;type=read:status=DATA:id=a\x1b\\"),
            Some(FramingFault::MissingMime)
        );
        assert_eq!(
            fault(b"\x1b]5522;type=read:status=DATA:mime=!!;AA==\x1b\\"),
            Some(FramingFault::Base64Value)
        );
        assert_eq!(
            fault(b"\x1b]5522;type=read:status=DATA:mime=AA==;AA\x1b\\"),
            Some(FramingFault::Payload)
        );
        let big = base64::encode(&vec![0_u8; KITTY_CLIPBOARD_DATA_CHUNK_BYTES + 1]);
        let packet = format!("\x1b]5522;type=read:status=DATA:mime=AA==;{big}\x1b\\");
        assert_eq!(fault(packet.as_bytes()), Some(FramingFault::ChunkTooLong));
    }
}
