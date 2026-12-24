// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Typed packets of the kitty clipboard protocol (`OSC 5522`).
//!
//! Typed packets of the kitty clipboard protocol (`OSC 5522`).
//!
//! One `OSC 5522 ; metadata ; payload ST` sequence is one packet. The parser
//! in `freminal-terminal-emulator` turns it into a
//! [`KittyClipboardParse`]; the
//! terminal handler decides what each outcome means for a read or a write in
//! flight. The types here keep the outcomes the handler must tell apart
//! distinct (a packet, a packet it must ignore, an unusable one) and keep every
//! byte the sender supplied out of `Debug` output: the payload, `mime`, `name`
//! and `pw` may be clipboard content, a file name or a password.
//!
//! Specification: <https://sw.kovidgoyal.net/kitty/clipboard/>.

use std::fmt;

/// Most `key=value` items read from one packet's metadata.
///
/// The protocol has six keys (`type`, `mime`, `name`, `pw`, `id`, `loc`), so a
/// longer list is not a packet any client sends; the cap bounds the work a
/// hostile one costs.
pub const MAX_KITTY_CLIPBOARD_KEYS: usize = 16;

/// Most bytes of a request `id` that are kept.
///
/// The protocol echoes `id` in every reply, so it is also the most a reply
/// repeats back. kitty truncates at 512 characters; freminal keeps half of
/// that, which is far more than any client needs for a tag.
pub const MAX_REQUEST_TAG_BYTES: usize = 256;

/// What a packet asks for (its `type` key).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketType {
    /// `type=read`: read the clipboard; the payload lists the MIME types asked
    /// for.
    Read,
    /// `type=write`: begin writing the clipboard.
    Write,
    /// `type=wdata`: one chunk of the data of a write in flight.
    Wdata,
    /// `type=walias`: make a MIME type an alias of another in a write in flight.
    Walias,
}

/// Which selection a packet addresses (its `loc` key).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardLocation {
    /// The system clipboard: no `loc`, or any value other than `primary`.
    Clipboard,
    /// The PRIMARY selection: `loc=primary`.
    Primary,
}

/// Whether every metadata item of a packet was a `key=value` pair.
///
/// A bare item (no `=`) is dropped and the rest of the packet is still read,
/// except while a write is in flight, where the packet aborts it. The parser
/// cannot know whether a write is in flight, so it reports what it dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetadataItems {
    /// Every item was a `key=value` pair.
    AllPairs,
    /// At least one item had no `=` and was dropped.
    BareItemDropped,
}

/// A metadata key whose value is base64 and failed to decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Base64Key {
    /// `mime`.
    Mime,
    /// `name`.
    Name,
    /// `pw`.
    Password,
}

/// Bytes the sender supplied that may be content or a secret.
///
/// `Debug` shows the length only, so a log line or panic message that formats
/// a packet cannot carry them.
#[derive(Clone, PartialEq, Eq)]
pub struct ClipboardBytes(Vec<u8>);

impl ClipboardBytes {
    /// Wrap `bytes`.
    #[must_use]
    pub const fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    /// The bytes.
    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }

    /// The number of bytes.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there are no bytes.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for ClipboardBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ClipboardBytes(<{} bytes>)", self.0.len())
    }
}

/// The `id` of a request: the tag a client chose so it can match replies to
/// requests, made of `[a-zA-Z0-9-_+.]` only and at most
/// [`MAX_REQUEST_TAG_BYTES`] long.
#[derive(Clone, PartialEq, Eq)]
pub struct RequestTag(String);

impl RequestTag {
    /// Build a tag from the `id` bytes as received: every character outside
    /// `[a-zA-Z0-9-_+.]` is removed, then what is left is cut to
    /// [`MAX_REQUEST_TAG_BYTES`]. `None` when nothing is left, so a reply never
    /// carries an empty `id=`.
    #[must_use]
    pub fn sanitise(raw: &[u8]) -> Option<Self> {
        let kept: String = raw
            .iter()
            .copied()
            .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'+' | b'.'))
            .take(MAX_REQUEST_TAG_BYTES)
            .map(char::from)
            .collect();
        (!kept.is_empty()).then_some(Self(kept))
    }

    /// The tag text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for RequestTag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RequestTag(<{} bytes>)", self.0.len())
    }
}

/// One well-formed packet.
///
/// `mime`, `name` and `pw` are decoded; `payload` is the base64 text exactly as
/// received, because a write's data is decoded as a stream across packets.
/// Whether a MIME type is acceptable is the consumer's decision, not the
/// parser's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KittyClipboardPacket {
    /// The packet's `type`.
    pub kind: PacketType,
    /// The selection the packet addresses.
    pub location: ClipboardLocation,
    /// The decoded `mime`, if the key was present.
    pub mime: Option<ClipboardBytes>,
    /// The decoded `name`, if the key was present.
    pub name: Option<ClipboardBytes>,
    /// The decoded `pw`, if the key was present.
    pub pw: Option<ClipboardBytes>,
    /// The sanitised `id`, if the key was present and anything is left of it.
    pub id: Option<RequestTag>,
    /// The payload, base64 text as received (possibly empty).
    pub payload: ClipboardBytes,
    /// Whether a bare metadata item was dropped.
    pub metadata: MetadataItems,
}

/// The outcome of parsing one `OSC 5522` packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KittyClipboardParse {
    /// A well-formed packet.
    Packet(KittyClipboardPacket),
    /// A packet whose `type` is missing or is not `read`, `write`, `wdata` or
    /// `walias`: no reply, but a bare item still aborts a write in flight.
    Unrecognised {
        /// Whether a bare metadata item was dropped.
        metadata: MetadataItems,
    },
    /// More than [`MAX_KITTY_CLIPBOARD_KEYS`] metadata items. Nothing past the
    /// cap is read, so the packet cannot be acted on.
    TooManyKeys,
    /// `mime`, `name` or `pw` of a packet of a known type was not strict padded
    /// base64.
    BadBase64 {
        /// The packet's `type`.
        kind: PacketType,
        /// The first key (in the order `mime`, `name`, `pw`) that failed.
        key: Base64Key,
        /// The sanitised `id`, so an error reply can echo it.
        id: Option<RequestTag>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_keeps_only_the_allowed_characters() {
        let tag = RequestTag::sanitise(b"a-Z_0+9.x").unwrap();
        assert_eq!(tag.as_str(), "a-Z_0+9.x");
        let tag = RequestTag::sanitise(b"a b\x1b]c;d=e:f\xffg\xc3\xa9").unwrap();
        assert_eq!(tag.as_str(), "abcdefg");
    }

    #[test]
    fn tag_with_nothing_left_is_none() {
        assert_eq!(RequestTag::sanitise(b""), None);
        assert_eq!(RequestTag::sanitise(b" ;:=\x1b\xff"), None);
    }

    #[test]
    fn tag_is_cut_after_stripping_not_before() {
        // 300 disallowed bytes in front must not use up the budget.
        let mut raw = vec![b' '; 300];
        raw.extend(std::iter::repeat_n(b'a', MAX_REQUEST_TAG_BYTES + 10));
        let tag = RequestTag::sanitise(&raw).unwrap();
        assert_eq!(tag.as_str().len(), MAX_REQUEST_TAG_BYTES);
    }

    #[test]
    fn tag_at_the_cap_is_whole_and_one_past_is_cut() {
        let at = vec![b'k'; MAX_REQUEST_TAG_BYTES];
        assert_eq!(
            RequestTag::sanitise(&at).unwrap().as_str().len(),
            MAX_REQUEST_TAG_BYTES
        );
        let over = vec![b'k'; MAX_REQUEST_TAG_BYTES + 1];
        assert_eq!(
            RequestTag::sanitise(&over).unwrap().as_str().len(),
            MAX_REQUEST_TAG_BYTES
        );
    }

    #[test]
    fn debug_never_shows_sender_bytes() {
        let packet = KittyClipboardPacket {
            kind: PacketType::Write,
            location: ClipboardLocation::Primary,
            mime: Some(ClipboardBytes::new(b"MIMESECRET".to_vec())),
            name: Some(ClipboardBytes::new(b"NAMESECRET".to_vec())),
            pw: Some(ClipboardBytes::new(b"PWSECRET".to_vec())),
            id: RequestTag::sanitise(b"IDSECRET"),
            payload: ClipboardBytes::new(b"PAYLOADSECRET".to_vec()),
            metadata: MetadataItems::AllPairs,
        };
        let bad = KittyClipboardParse::BadBase64 {
            kind: PacketType::Write,
            key: Base64Key::Password,
            id: RequestTag::sanitise(b"IDSECRET"),
        };
        for shown in [
            format!("{packet:?}"),
            format!("{packet:#?}"),
            format!("{:?}", KittyClipboardParse::Packet(packet)),
            format!("{bad:?}"),
        ] {
            assert!(!shown.contains("SECRET"), "got: {shown}");
        }
        assert!(format!("{:?}", ClipboardBytes::new(vec![0; 7])).contains("7 bytes"));
    }

    #[test]
    fn bytes_accessors() {
        let bytes = ClipboardBytes::new(vec![1, 2, 3]);
        assert_eq!(bytes.as_slice(), &[1, 2, 3]);
        assert_eq!(bytes.len(), 3);
        assert!(!bytes.is_empty());
        assert!(ClipboardBytes::new(Vec::new()).is_empty());
    }
}
