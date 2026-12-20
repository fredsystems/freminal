// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The write half of the kitty clipboard protocol (`OSC 5522`); the read half
//! is in `kitty_clipboard_read`.
//!
//! Specification: <https://sw.kovidgoyal.net/kitty/clipboard/>. A write is
//! several packets: `type=write` opens it, `type=wdata:mime=<type>` packets
//! carry each type's data as base64 (a type's chunks together, types in
//! sequence), `type=walias` names aliases, and an empty `type=wdata` ends it.
//!
//! [`KittyClipboardWrite`] is the state machine, one per pane. It decodes the
//! data as it arrives (a chunk need not end on a base64 quantum boundary),
//! holds it under named caps, and on the end packet hands the result to the GUI
//! as [`WindowManipulation::SetClipboardContent`]. The GUI applies the security
//! policy and answers `DONE`, `EPERM` or `EIO` once the clipboard has taken the
//! data. Every error the terminal itself can see (`EINVAL`, `EFBIG`, `ENOSYS`,
//! `EIO` for a type the host cannot carry) is answered here, at once and in
//! stream order, and the rest of that write is then ignored until the next
//! `type=write`.
//!
//! A new `type=write` replaces a write in flight without answering it. A
//! packet that was over the parser's cap, or cut by CAN or SUB, aborts a write
//! in flight with `EINVAL` (its data is lost); with no write in flight it is
//! ignored. Nothing in a packet's payload, `mime` or `name` is logged.

use freminal_common::base64::{self, StreamDecoder};
use freminal_common::buffer_states::kitty_clipboard::{
    ClipboardBytes, ClipboardLocation, KittyClipboardPacket, KittyClipboardParse, MetadataItems,
    PacketType, RequestTag,
};
use freminal_common::buffer_states::window_manipulation::{
    KittyClipboardWriteData, WindowManipulation,
};
use freminal_common::host_capabilities::{ClipboardMimeSupport, PrimarySelection};

use crate::io::KittyClipboardStatus;

use super::TerminalHandler;

/// Most decoded bytes one write may hold, summed over its MIME types.
///
/// kitty's spec requires a terminal to accept at least 64 MB before it answers
/// `EFBIG`; freminal accepts exactly that. Data past it is refused one byte
/// over the cap.
pub const MAX_KITTY_CLIPBOARD_WRITE_BYTES: usize = 64 * 1024 * 1024;

/// Most MIME types one write may carry (data entries and aliases each).
///
/// A write over it is answered `EFBIG`, not `EINVAL`: it is well formed, and
/// the terminal limit is what it exceeds, as it is for the byte cap.
pub const MAX_KITTY_CLIPBOARD_WRITE_TYPES: usize = 64;

/// Longest MIME type name a write may use, in bytes.
///
/// Mirrors the clipboard crate's own limit, which this crate cannot depend on;
/// the GUI re-validates every name with the clipboard crate's type and has a
/// test that keeps the two numbers equal.
pub const MAX_KITTY_CLIPBOARD_MIME_BYTES: usize = 256;

/// Whether `name` is one of the spellings of plain text a text-only clipboard
/// backend can carry: `text/plain`, `text/plain;charset=utf-8` (any letter
/// case), `UTF8_STRING`, `STRING` or `TEXT`.
///
/// Mirrors the clipboard crate's `MimeType::is_text_plain_spelling`; the GUI has
/// a test that keeps the two in step.
#[must_use]
pub fn is_text_plain_spelling(name: &str) -> bool {
    name.eq_ignore_ascii_case("text/plain")
        || name.eq_ignore_ascii_case("text/plain;charset=utf-8")
        || matches!(name, "UTF8_STRING" | "STRING" | "TEXT")
}

/// Why a write stopped, and what the program is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriteError {
    /// Malformed data or an unusable packet: `EINVAL`.
    Invalid,
    /// Over the byte or type-count cap: `EFBIG`.
    TooBig,
    /// A type the clipboard backend cannot carry: `EIO`.
    NotCarried,
}

impl WriteError {
    const fn status(self) -> KittyClipboardStatus {
        match self {
            Self::Invalid => KittyClipboardStatus::Einval,
            Self::TooBig => KittyClipboardStatus::Efbig,
            Self::NotCarried => KittyClipboardStatus::Eio,
        }
    }
}

/// One MIME type's data so far.
struct WriteEntry {
    /// The type name: non-empty printable ASCII, so valid UTF-8.
    mime: String,
    /// The decoded bytes.
    data: Vec<u8>,
}

/// Shows how much was collected and nothing of it: the type name is chosen by
/// the program and the bytes are what the user copied, and neither belongs in a
/// log or a panic message.
impl std::fmt::Debug for WriteEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WriteEntry")
            .field("name_len", &self.mime.len())
            .field("bytes", &self.data.len())
            .finish()
    }
}

/// A write that has started and not ended.
pub(super) struct WriteInFlight {
    /// The request's `id`, echoed in every answer.
    tag: Option<RequestTag>,
    /// The selection being written.
    location: ClipboardLocation,
    /// The types, in the order they first arrived.
    entries: Vec<WriteEntry>,
    /// `(alias, target)` pairs, in the order they arrived.
    aliases: Vec<(String, String)>,
    /// Index into `entries` of the type whose chunks are arriving, with the
    /// decoder carrying its partial base64 quantum.
    open: Option<(usize, StreamDecoder)>,
    /// Decoded bytes held, over every entry.
    total_bytes: usize,
}

/// Counts and state only: no type name, alias, byte or request id.
impl std::fmt::Debug for WriteInFlight {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WriteInFlight")
            .field("has_tag", &self.tag.is_some())
            .field("location", &self.location)
            .field("entries", &self.entries)
            .field("aliases", &self.aliases.len())
            .field("receiving", &self.open.is_some())
            .field("total_bytes", &self.total_bytes)
            .finish()
    }
}

/// Where a pane's kitty clipboard write stands.
#[derive(Debug, Default)]
pub(super) enum KittyClipboardWrite {
    /// No write is open.
    #[default]
    Idle,
    /// A write is open and its packets are being collected.
    Writing(WriteInFlight),
    /// A write failed and has been answered; its remaining packets are ignored
    /// until the next `type=write`.
    Discarding,
}

/// The `OSC 5522` body of a write answer: `5522;type=write:status=<S>` and
/// `:id=<tag>` when the request had one.
///
/// The tag is already restricted to `[a-zA-Z0-9-_+.]` by its type, so it can
/// carry no control byte. One function builds every write answer, the ones the
/// handler sends itself and the ones the GUI sends, so they cannot differ.
pub(super) fn write_answer_body(tag: Option<&RequestTag>, status: KittyClipboardStatus) -> String {
    let mut body = format!("5522;type=write:status={}", status.as_str());
    if let Some(tag) = tag {
        body.push_str(":id=");
        body.push_str(tag.as_str());
    }
    body
}

/// A MIME type name from a packet: non-empty, at most
/// [`MAX_KITTY_CLIPBOARD_MIME_BYTES`], printable ASCII with no space.
pub(super) fn mime_name(bytes: &ClipboardBytes) -> Option<String> {
    let raw = bytes.as_slice();
    if raw.is_empty()
        || raw.len() > MAX_KITTY_CLIPBOARD_MIME_BYTES
        || !raw.iter().all(u8::is_ascii_graphic)
    {
        return None;
    }
    String::from_utf8(raw.to_vec()).ok()
}

impl WriteInFlight {
    const fn new(tag: Option<RequestTag>, location: ClipboardLocation) -> Self {
        Self {
            tag,
            location,
            entries: Vec::new(),
            aliases: Vec::new(),
            open: None,
            total_bytes: 0,
        }
    }

    /// Close the type whose chunks were arriving. Its base64 must end on a
    /// complete, padded quantum; anything else is `EINVAL`.
    fn close_open_entry(&mut self) -> Result<(), WriteError> {
        let Some((index, decoder)) = self.open.take() else {
            return Ok(());
        };
        let Some(entry) = self.entries.get_mut(index) else {
            return Ok(());
        };
        let before = entry.data.len();
        decoder
            .finish(&mut entry.data)
            .map_err(|_| WriteError::Invalid)?;
        let added = entry.data.len().saturating_sub(before);
        self.add_bytes(added)
    }

    /// Count `added` decoded bytes, refusing the write one byte past the cap.
    const fn add_bytes(&mut self, added: usize) -> Result<(), WriteError> {
        self.add_bytes_within(added, MAX_KITTY_CLIPBOARD_WRITE_BYTES)
    }

    /// [`Self::add_bytes`] against `limit`, so the boundary can be tested
    /// without feeding the real cap's worth of data.
    const fn add_bytes_within(&mut self, added: usize, limit: usize) -> Result<(), WriteError> {
        self.total_bytes = self.total_bytes.saturating_add(added);
        if self.total_bytes > limit {
            return Err(WriteError::TooBig);
        }
        Ok(())
    }

    /// Make `mime` the type chunks are arriving for, closing the previous one.
    ///
    /// A type seen before continues its entry (its chunks are joined) rather
    /// than becoming a second entry of the same name.
    fn open_entry(
        &mut self,
        mime: String,
        mime_support: ClipboardMimeSupport,
    ) -> Result<(), WriteError> {
        if let Some((index, _)) = &self.open
            && self.entries.get(*index).is_some_and(|e| e.mime == mime)
        {
            return Ok(());
        }
        self.close_open_entry()?;
        let index = if let Some(index) = self.entries.iter().position(|e| e.mime == mime) {
            index
        } else {
            if self.entries.len() >= MAX_KITTY_CLIPBOARD_WRITE_TYPES {
                return Err(WriteError::TooBig);
            }
            if mime_support == ClipboardMimeSupport::TextOnly && !is_text_plain_spelling(&mime) {
                return Err(WriteError::NotCarried);
            }
            self.entries.push(WriteEntry {
                mime,
                data: Vec::new(),
            });
            self.entries.len().saturating_sub(1)
        };
        self.open = Some((index, StreamDecoder::strict()));
        Ok(())
    }

    /// Decode one chunk of the open type's data.
    fn feed(&mut self, chunk: &[u8]) -> Result<(), WriteError> {
        let Some((index, decoder)) = self.open.as_mut() else {
            return Ok(());
        };
        let Some(entry) = self.entries.get_mut(*index) else {
            return Ok(());
        };
        let before = entry.data.len();
        decoder
            .feed(chunk, &mut entry.data)
            .map_err(|_| WriteError::Invalid)?;
        let added = entry.data.len().saturating_sub(before);
        self.add_bytes(added)
    }

    /// Record the aliases of `target`: the payload is the strictly padded
    /// base64 of a whitespace-separated list of names.
    fn add_aliases(&mut self, target: &str, payload: &[u8]) -> Result<(), WriteError> {
        let list = base64::decode_strict(payload).map_err(|_| WriteError::Invalid)?;
        for name in list
            .split(u8::is_ascii_whitespace)
            .filter(|name| !name.is_empty())
        {
            let alias =
                mime_name(&ClipboardBytes::new(name.to_vec())).ok_or(WriteError::Invalid)?;
            if self.aliases.len() >= MAX_KITTY_CLIPBOARD_WRITE_TYPES {
                return Err(WriteError::TooBig);
            }
            self.aliases.push((alias, target.to_owned()));
        }
        Ok(())
    }

    /// The command that hands the write to the GUI. An alias whose target never
    /// got data is dropped: it would name nothing.
    fn finish(mut self) -> Result<WindowManipulation, WriteError> {
        self.close_open_entry()?;
        let Self {
            tag,
            location,
            entries,
            aliases,
            ..
        } = self;
        let aliases = aliases
            .into_iter()
            .filter(|(_, target)| entries.iter().any(|e| &e.mime == target))
            .collect();
        let entries = entries.into_iter().map(|e| (e.mime, e.data)).collect();
        Ok(WindowManipulation::SetClipboardContent {
            tag,
            location,
            data: KittyClipboardWriteData::new(entries, aliases),
        })
    }
}

impl TerminalHandler {
    /// Answer a write: `status` for the write tagged `tag`, queued with the
    /// pane's other statuses (see `kitty_clipboard_status`), framed like every
    /// other reply (S8C1T-aware, never tmux-wrapped).
    pub(super) fn answer_kitty_clipboard_write(
        &mut self,
        tag: Option<&RequestTag>,
        status: KittyClipboardStatus,
    ) {
        self.queue_kitty_status(write_answer_body(tag, status));
    }

    /// Stop the write in flight with `error`: answer it once and ignore the
    /// rest of it. Does nothing when no write is open.
    fn abort_kitty_clipboard_write(&mut self, error: WriteError) {
        if let KittyClipboardWrite::Writing(write) = std::mem::take(&mut self.kitty_clipboard_write)
        {
            self.answer_kitty_clipboard_write(write.tag.as_ref(), error.status());
            self.kitty_clipboard_write = KittyClipboardWrite::Discarding;
        }
    }

    /// Act on one parsed `OSC 5522` packet.
    ///
    /// A read packet is handed to the read half and leaves a write in flight
    /// alone, except that a bare metadata item aborts it like any other packet.
    pub(super) fn handle_kitty_clipboard(&mut self, parse: &KittyClipboardParse) {
        match parse {
            KittyClipboardParse::Packet(packet) => self.kitty_clipboard_packet(packet),
            KittyClipboardParse::Unrecognised { metadata } => {
                if *metadata == MetadataItems::BareItemDropped {
                    self.abort_kitty_clipboard_write(WriteError::Invalid);
                }
            }
            KittyClipboardParse::TooManyKeys => {
                self.abort_kitty_clipboard_write(WriteError::Invalid);
            }
            KittyClipboardParse::BadBase64 { kind, id, .. } => match kind {
                // A new write, even a broken one, replaces the write in flight
                // without an answer; the broken one is answered and refused.
                PacketType::Write => {
                    self.kitty_clipboard_write = KittyClipboardWrite::Discarding;
                    self.answer_kitty_clipboard_write(id.as_ref(), KittyClipboardStatus::Einval);
                }
                PacketType::Wdata | PacketType::Walias => {
                    self.abort_kitty_clipboard_write(WriteError::Invalid);
                }
                // An unreadable read is ignored, with no reply.
                PacketType::Read => {
                    tracing::debug!("OSC 5522 read with unreadable base64 ignored");
                }
            },
        }
    }

    /// A packet the parser accepted that was cut by CAN or SUB, or went over
    /// the cap: a write in flight cannot be completed from what remains.
    pub(super) fn abort_kitty_clipboard_write_on_lost_packet(&mut self) {
        self.abort_kitty_clipboard_write(WriteError::Invalid);
    }

    fn kitty_clipboard_packet(&mut self, packet: &KittyClipboardPacket) {
        // A bare metadata item is dropped silently, except that it aborts a
        // write in flight. A `type=write` is exempt: it replaces that write
        // quietly.
        if packet.metadata == MetadataItems::BareItemDropped && packet.kind != PacketType::Write {
            self.abort_kitty_clipboard_write(WriteError::Invalid);
        }
        match packet.kind {
            PacketType::Write => self.begin_kitty_clipboard_write(packet),
            PacketType::Wdata => self.kitty_clipboard_wdata(packet),
            PacketType::Walias => self.kitty_clipboard_walias(packet),
            PacketType::Read => {
                // A read packet with a bare metadata item is dropped silently.
                if packet.metadata == MetadataItems::BareItemDropped {
                    tracing::debug!("OSC 5522 read with a bare metadata item ignored");
                } else {
                    self.handle_kitty_clipboard_read(packet);
                }
            }
        }
    }

    fn begin_kitty_clipboard_write(&mut self, packet: &KittyClipboardPacket) {
        // CW7: a write in flight is replaced, and the old one is not answered.
        self.kitty_clipboard_write = KittyClipboardWrite::Idle;
        let location = packet.location;
        if location == ClipboardLocation::Primary
            && self.host_capabilities.kitty_clipboard.primary == PrimarySelection::Unavailable
        {
            self.kitty_clipboard_write = KittyClipboardWrite::Discarding;
            self.answer_kitty_clipboard_write(packet.id.as_ref(), KittyClipboardStatus::Enosys);
            return;
        }
        self.kitty_clipboard_write =
            KittyClipboardWrite::Writing(WriteInFlight::new(packet.id.clone(), location));
    }

    fn kitty_clipboard_wdata(&mut self, packet: &KittyClipboardPacket) {
        let mime_support = self.host_capabilities.kitty_clipboard.mime;
        let KittyClipboardWrite::Writing(write) = &mut self.kitty_clipboard_write else {
            return;
        };
        let outcome = match (&packet.mime, packet.payload.is_empty()) {
            // Data with no type to put it under.
            (None, false) => Err(WriteError::Invalid),
            // An empty chunk with no type ends the write.
            (None, true) => {
                return self.end_kitty_clipboard_write();
            }
            (Some(mime), _) => mime_name(mime).ok_or(WriteError::Invalid).and_then(|name| {
                write.open_entry(name, mime_support)?;
                write.feed(packet.payload.as_slice())
            }),
        };
        if let Err(error) = outcome {
            self.abort_kitty_clipboard_write(error);
        }
    }

    fn kitty_clipboard_walias(&mut self, packet: &KittyClipboardPacket) {
        let KittyClipboardWrite::Writing(write) = &mut self.kitty_clipboard_write else {
            return;
        };
        let outcome = packet
            .mime
            .as_ref()
            .and_then(mime_name)
            .ok_or(WriteError::Invalid)
            .and_then(|target| write.add_aliases(&target, packet.payload.as_slice()));
        if let Err(error) = outcome {
            self.abort_kitty_clipboard_write(error);
        }
    }

    /// The empty `wdata` arrived: hand the write to the GUI, which answers it.
    fn end_kitty_clipboard_write(&mut self) {
        let KittyClipboardWrite::Writing(write) = std::mem::take(&mut self.kitty_clipboard_write)
        else {
            return;
        };
        let tag = write.tag.clone();
        match write.finish() {
            Ok(command) => {
                if let WindowManipulation::SetClipboardContent { data, .. } = &command {
                    tracing::debug!(
                        "OSC 5522 write complete: {} types, {} bytes",
                        data.entries().len(),
                        data.total_bytes()
                    );
                }
                self.window_commands.push(command);
            }
            Err(error) => {
                self.answer_kitty_clipboard_write(tag.as_ref(), error.status());
                self.kitty_clipboard_write = KittyClipboardWrite::Discarding;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write() -> WriteInFlight {
        WriteInFlight::new(None, ClipboardLocation::Clipboard)
    }

    #[test]
    fn a_total_of_exactly_the_limit_is_accepted_and_one_byte_more_is_too_big() {
        let mut exact = write();
        assert_eq!(exact.add_bytes_within(7, 10), Ok(()));
        assert_eq!(exact.add_bytes_within(3, 10), Ok(()));
        assert_eq!(exact.add_bytes_within(1, 10), Err(WriteError::TooBig));
    }

    #[test]
    fn a_single_addition_past_the_limit_is_too_big() {
        assert_eq!(write().add_bytes_within(11, 10), Err(WriteError::TooBig));
    }

    #[test]
    fn the_real_limit_is_what_a_write_is_held_to() {
        let mut at_cap = write();
        assert_eq!(at_cap.add_bytes(MAX_KITTY_CLIPBOARD_WRITE_BYTES), Ok(()));
        assert_eq!(at_cap.add_bytes(1), Err(WriteError::TooBig));
    }
}
