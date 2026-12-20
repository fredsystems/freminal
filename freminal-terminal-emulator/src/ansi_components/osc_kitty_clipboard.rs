// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! OSC 5522 — kitty clipboard protocol packet parser.
//!
//! ```text
//! OSC 5522 ; key=value(:key=value)* [ ; payload ] ST
//! ```
//!
//! Specification: <https://sw.kovidgoyal.net/kitty/clipboard/>. The parser
//! turns one packet into a [`KittyClipboardParse`]; it holds no state, so what
//! a packet means for a read or a write in flight is the handler's decision.
//!
//! The rules, in order:
//!
//! 1. The metadata is everything up to the first `;` after the OSC number, the
//!    payload everything after it. The payload is kept as received (base64
//!    text): a write's data is decoded as a stream across packets.
//! 2. The metadata is `:`-separated and read with at most
//!    [`MAX_KITTY_CLIPBOARD_KEYS`] items; one more makes the packet
//!    [`KittyClipboardParse::TooManyKeys`]. An item without `=` is dropped and
//!    reported ([`MetadataItems::BareItemDropped`]); empty items are skipped.
//! 3. Unknown keys are ignored. A repeated key takes its last value.
//! 4. A missing or unknown `type` is [`KittyClipboardParse::Unrecognised`].
//! 5. `mime`, `name` and `pw` are strict padded base64 (RFC 4648 section 4,
//!    no whitespace): input that does not decode is rejected, never skipped
//!    ([`KittyClipboardParse::BadBase64`]). Only the value that wins (the last
//!    of a repeated key) is decoded.
//! 6. `id` keeps only `[a-zA-Z0-9-_+.]` and at most
//!    [`MAX_REQUEST_TAG_BYTES`](freminal_common::buffer_states::kitty_clipboard::MAX_REQUEST_TAG_BYTES)
//!    of those.
//! 7. `loc=primary` addresses the PRIMARY selection; any other value, or none,
//!    the clipboard (the specification defines no other location, and kitty
//!    treats every value but `primary` as the clipboard).

use freminal_common::base64::{self, Base64Error};
use freminal_common::buffer_states::kitty_clipboard::{
    Base64Key, ClipboardBytes, ClipboardLocation, KittyClipboardPacket, KittyClipboardParse,
    MAX_KITTY_CLIPBOARD_KEYS, MetadataItems, PacketType, RequestTag,
};
use freminal_common::buffer_states::osc::AnsiOscType;
use freminal_common::buffer_states::terminal_output::TerminalOutput;
use freminal_common::key_value::{KeyValueError, KeyValueItem, KeyValueSeparator, tokenize};

/// The raw (still encoded) values of the keys a packet can carry. A repeated
/// key overwrites, so the last one wins.
#[derive(Default)]
struct RawKeys<'a> {
    kind: Option<&'a [u8]>,
    location: Option<&'a [u8]>,
    id: Option<&'a [u8]>,
    mime: Option<&'a [u8]>,
    name: Option<&'a [u8]>,
    pw: Option<&'a [u8]>,
}

impl<'a> RawKeys<'a> {
    /// Record `value` under `key`; unknown keys are ignored.
    const fn set(&mut self, key: &[u8], value: &'a [u8]) {
        match key {
            b"type" => self.kind = Some(value),
            b"loc" => self.location = Some(value),
            b"id" => self.id = Some(value),
            b"mime" => self.mime = Some(value),
            b"name" => self.name = Some(value),
            b"pw" => self.pw = Some(value),
            _ => {}
        }
    }
}

/// The packet type a `type` value names, if it names one.
fn packet_type(value: Option<&[u8]>) -> Option<PacketType> {
    match value? {
        b"read" => Some(PacketType::Read),
        b"write" => Some(PacketType::Write),
        b"wdata" => Some(PacketType::Wdata),
        b"walias" => Some(PacketType::Walias),
        _ => None,
    }
}

/// Decode one optional base64 key: absent stays absent, undecodable is an
/// error.
fn decode_key(value: Option<&[u8]>) -> Result<Option<ClipboardBytes>, Base64Error> {
    value.map_or(Ok(None), |encoded| {
        base64::decode_strict(encoded).map(|bytes| Some(ClipboardBytes::new(bytes)))
    })
}

/// Parse the text of an `OSC 5522` body after its number and the `;` that
/// follows it: `metadata [ ; payload ]`.
#[must_use]
pub fn parse_kitty_clipboard(after_number: &[u8]) -> KittyClipboardParse {
    let (metadata, payload) =
        after_number
            .iter()
            .position(|b| *b == b';')
            .map_or((after_number, &[][..]), |at| {
                let (metadata, rest) = after_number.split_at(at);
                (metadata, rest.get(1..).unwrap_or_default())
            });

    let mut raw = RawKeys::default();
    let mut items = MetadataItems::AllPairs;
    for item in tokenize(metadata, KeyValueSeparator::Colon, MAX_KITTY_CLIPBOARD_KEYS) {
        match item {
            Ok(KeyValueItem::Pair { key, value }) => raw.set(key, value),
            Ok(KeyValueItem::Bare(_)) => items = MetadataItems::BareItemDropped,
            Err(KeyValueError::TooManyItems { .. }) => return KittyClipboardParse::TooManyKeys,
        }
    }

    let Some(kind) = packet_type(raw.kind) else {
        return KittyClipboardParse::Unrecognised { metadata: items };
    };
    let id = raw.id.and_then(RequestTag::sanitise);

    let bad = |key| KittyClipboardParse::BadBase64 {
        kind,
        key,
        id: id.clone(),
    };
    let Ok(mime) = decode_key(raw.mime) else {
        return bad(Base64Key::Mime);
    };
    let Ok(name) = decode_key(raw.name) else {
        return bad(Base64Key::Name);
    };
    let Ok(pw) = decode_key(raw.pw) else {
        return bad(Base64Key::Password);
    };

    let location = if raw.location == Some(b"primary") {
        ClipboardLocation::Primary
    } else {
        ClipboardLocation::Clipboard
    };

    KittyClipboardParse::Packet(KittyClipboardPacket {
        kind,
        location,
        mime,
        name,
        pw,
        id,
        payload: ClipboardBytes::new(payload.to_vec()),
        metadata: items,
    })
}

/// Handle OSC 5522 from the raw body (`5522[;metadata[;payload]]`): push the
/// parsed packet. A body with no `;` has no metadata, so it has no `type`.
pub fn handle_osc_kitty_clipboard(raw_params: &[u8], output: &mut Vec<TerminalOutput>) {
    let after_number = raw_params
        .iter()
        .position(|b| *b == b';')
        .and_then(|sep| raw_params.get(sep + 1..))
        .unwrap_or_default();
    output.push(TerminalOutput::OscResponse(AnsiOscType::KittyClipboard(
        parse_kitty_clipboard(after_number),
    )));
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::kitty_clipboard::MAX_REQUEST_TAG_BYTES;

    /// Parse a packet that must be well formed.
    fn packet(after_number: &[u8]) -> KittyClipboardPacket {
        match parse_kitty_clipboard(after_number) {
            KittyClipboardParse::Packet(packet) => packet,
            other => panic!("expected a packet, got {other:?}"),
        }
    }

    fn bytes(value: &[u8]) -> ClipboardBytes {
        ClipboardBytes::new(value.to_vec())
    }

    #[test]
    fn read_packet() {
        let p = packet(b"type=read:id=r1;dGV4dC9wbGFpbg==");
        assert_eq!(p.kind, PacketType::Read);
        assert_eq!(p.location, ClipboardLocation::Clipboard);
        assert_eq!(p.id, RequestTag::sanitise(b"r1"));
        assert_eq!(p.mime, None);
        // The payload is left as received, never decoded.
        assert_eq!(p.payload, ClipboardBytes::new(b"dGV4dC9wbGFpbg==".to_vec()));
        assert_eq!(p.metadata, MetadataItems::AllPairs);
    }

    #[test]
    fn write_packet_with_every_key() {
        // mime = "text/plain", name = "me", pw = "pw"
        let p = packet(b"type=write:loc=primary:id=w-1:mime=dGV4dC9wbGFpbg==:name=bWU=:pw=cHc=");
        assert_eq!(p.kind, PacketType::Write);
        assert_eq!(p.location, ClipboardLocation::Primary);
        assert_eq!(p.mime, Some(bytes(b"text/plain")));
        assert_eq!(p.name, Some(bytes(b"me")));
        assert_eq!(p.pw, Some(bytes(b"pw")));
        assert_eq!(p.id, RequestTag::sanitise(b"w-1"));
        assert!(p.payload.is_empty());
    }

    #[test]
    fn wdata_packet() {
        let p = packet(b"type=wdata:mime=dGV4dC9wbGFpbg==;aGVsbG8=");
        assert_eq!(p.kind, PacketType::Wdata);
        assert_eq!(p.mime, Some(bytes(b"text/plain")));
        assert_eq!(p.payload, ClipboardBytes::new(b"aGVsbG8=".to_vec()));
    }

    #[test]
    fn walias_packet() {
        // mime = "image/png"; payload = base64 of the aliased type.
        let p = packet(b"type=walias:mime=aW1hZ2UvcG5n;aW1hZ2UvYXBuZw==");
        assert_eq!(p.kind, PacketType::Walias);
        assert_eq!(p.mime, Some(bytes(b"image/png")));
        assert_eq!(p.payload.as_slice(), b"aW1hZ2UvYXBuZw==");
    }

    #[test]
    fn payload_may_be_absent_or_empty_and_keeps_later_semicolons() {
        assert!(packet(b"type=read").payload.is_empty());
        assert!(packet(b"type=read;").payload.is_empty());
        assert_eq!(packet(b"type=wdata;a;b").payload.as_slice(), b"a;b");
    }

    #[test]
    fn location_other_than_primary_is_the_clipboard() {
        for loc in [
            &b"loc=primary"[..],
            b"loc=Primary",
            b"loc=",
            b"loc=secondary",
        ] {
            let mut meta = b"type=read:".to_vec();
            meta.extend_from_slice(loc);
            let expected = if loc == b"loc=primary" {
                ClipboardLocation::Primary
            } else {
                ClipboardLocation::Clipboard
            };
            assert_eq!(packet(&meta).location, expected, "{loc:?}");
        }
        assert_eq!(packet(b"type=read").location, ClipboardLocation::Clipboard);
    }

    #[test]
    fn missing_or_unknown_type_is_unrecognised() {
        for meta in [
            &b""[..],
            b"id=x",
            b"type=",
            b"type=READ",
            b"type=reads",
            b"type=rea",
            b"type=config",
        ] {
            assert_eq!(
                parse_kitty_clipboard(meta),
                KittyClipboardParse::Unrecognised {
                    metadata: MetadataItems::AllPairs
                },
                "{meta:?}"
            );
        }
    }

    #[test]
    fn an_unknown_type_with_a_bad_key_is_still_just_unrecognised() {
        assert_eq!(
            parse_kitty_clipboard(b"type=nope:mime=!!!!"),
            KittyClipboardParse::Unrecognised {
                metadata: MetadataItems::AllPairs
            }
        );
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let p = packet(b"type=read:foo=bar:x=:=y");
        assert_eq!(p.kind, PacketType::Read);
        assert_eq!(p.metadata, MetadataItems::AllPairs);
    }

    #[test]
    fn a_repeated_key_takes_the_last_value() {
        assert_eq!(packet(b"type=read:type=write").kind, PacketType::Write);
        assert_eq!(
            packet(b"type=read:loc=primary:loc=clipboard").location,
            ClipboardLocation::Clipboard
        );
        assert_eq!(
            packet(b"type=read:id=a:id=b").id,
            RequestTag::sanitise(b"b")
        );
        // The first mime is not valid base64, but it lost: only the winner is
        // decoded.
        assert_eq!(
            packet(b"type=write:mime=!!!!:mime=dGV4dC9wbGFpbg==").mime,
            Some(bytes(b"text/plain"))
        );
        // A repeated key that ends invalid is rejected.
        assert!(matches!(
            parse_kitty_clipboard(b"type=write:mime=dGV4dC9wbGFpbg==:mime=!!!!"),
            KittyClipboardParse::BadBase64 {
                key: Base64Key::Mime,
                ..
            }
        ));
    }

    #[test]
    fn a_bare_item_is_dropped_and_reported() {
        let p = packet(b"type=read:junk:id=x");
        assert_eq!(p.metadata, MetadataItems::BareItemDropped);
        assert_eq!(p.id, RequestTag::sanitise(b"x"));
        assert_eq!(
            parse_kitty_clipboard(b"junk"),
            KittyClipboardParse::Unrecognised {
                metadata: MetadataItems::BareItemDropped
            }
        );
        // An empty item is not an item.
        assert_eq!(
            packet(b"type=read::id=x:").metadata,
            MetadataItems::AllPairs
        );
    }

    #[test]
    fn id_is_stripped_then_truncated() {
        let p = packet(b"type=read:id=a b/c\x01d.e-f_g+h");
        assert_eq!(p.id.unwrap().as_str(), "abcd.e-f_g+h");
        // Nothing left: no id at all.
        assert_eq!(packet(b"type=read:id=/ /").id, None);
        assert_eq!(packet(b"type=read:id=").id, None);

        let mut at = b"type=read:id=".to_vec();
        at.extend(std::iter::repeat_n(b'i', MAX_REQUEST_TAG_BYTES));
        assert_eq!(
            packet(&at).id.unwrap().as_str().len(),
            MAX_REQUEST_TAG_BYTES
        );
        let mut over = at.clone();
        over.push(b'i');
        assert_eq!(
            packet(&over).id.unwrap().as_str().len(),
            MAX_REQUEST_TAG_BYTES
        );
    }

    #[test]
    fn strict_base64_rejects_whitespace_padding_and_alphabet_errors() {
        for (key, field) in [
            ("mime", Base64Key::Mime),
            ("name", Base64Key::Name),
            ("pw", Base64Key::Password),
        ] {
            for bad in [
                &b"YQ"[..],          // length not a multiple of 4
                b"YQ=",              // short padding
                b"YQ=A",             // padding not at the end
                b"=YQ=",             // leading padding
                b"Y Q==",            // whitespace
                b"YQ==\n",           // trailing whitespace
                b"Y\tQ=",            // tab
                b"YQ*=",             // outside the alphabet
                b"YQ-_",             // URL-safe alphabet
                b"YWJjZA==YQ==",     // padding mid-stream
                b"\xff\xfe\xfd\xfc", // not text
            ] {
                let mut meta = format!("type=write:id=e:{key}=").into_bytes();
                meta.extend_from_slice(bad);
                assert_eq!(
                    parse_kitty_clipboard(&meta),
                    KittyClipboardParse::BadBase64 {
                        kind: PacketType::Write,
                        key: field,
                        id: RequestTag::sanitise(b"e"),
                    },
                    "{key}={bad:?}"
                );
            }
        }
    }

    #[test]
    fn bad_base64_carries_the_packet_type_and_the_first_failing_key() {
        for (name, kind) in [
            ("read", PacketType::Read),
            ("write", PacketType::Write),
            ("wdata", PacketType::Wdata),
            ("walias", PacketType::Walias),
        ] {
            let meta = format!("type={name}:pw=!!!!:name=!!!!:mime=!!!!");
            assert_eq!(
                parse_kitty_clipboard(meta.as_bytes()),
                KittyClipboardParse::BadBase64 {
                    kind,
                    key: Base64Key::Mime,
                    id: None
                }
            );
        }
        assert!(matches!(
            parse_kitty_clipboard(b"type=read:pw=!!!!:name=!!!!"),
            KittyClipboardParse::BadBase64 {
                key: Base64Key::Name,
                ..
            }
        ));
    }

    #[test]
    fn an_empty_base64_value_decodes_to_empty_bytes() {
        let p = packet(b"type=write:mime=:name=:pw=");
        assert_eq!(p.mime, Some(bytes(b"")));
        assert_eq!(p.name, Some(bytes(b"")));
        assert_eq!(p.pw, Some(bytes(b"")));
    }

    #[test]
    fn a_bad_payload_is_not_the_parsers_business() {
        let p = packet(b"type=wdata;not base64 at all!!");
        assert_eq!(p.payload.as_slice(), b"not base64 at all!!");
    }

    #[test]
    fn key_cap_is_exact() {
        let keys = |count: usize| {
            let mut meta = b"type=read".to_vec();
            for index in 1..count {
                meta.extend_from_slice(format!(":k{index}=v").as_bytes());
            }
            meta
        };
        assert!(matches!(
            parse_kitty_clipboard(&keys(MAX_KITTY_CLIPBOARD_KEYS)),
            KittyClipboardParse::Packet(_)
        ));
        assert_eq!(
            parse_kitty_clipboard(&keys(MAX_KITTY_CLIPBOARD_KEYS + 1)),
            KittyClipboardParse::TooManyKeys
        );
        // A bare item counts toward the cap like any other.
        let mut bare = keys(MAX_KITTY_CLIPBOARD_KEYS);
        bare.extend_from_slice(b":bare");
        assert_eq!(
            parse_kitty_clipboard(&bare),
            KittyClipboardParse::TooManyKeys
        );
    }

    #[test]
    fn handler_entry_splits_the_number_off_and_pushes_one_output() {
        let mut output = Vec::new();
        handle_osc_kitty_clipboard(b"5522;type=read:id=q;eA==", &mut output);
        assert_eq!(
            output,
            [TerminalOutput::OscResponse(AnsiOscType::KittyClipboard(
                parse_kitty_clipboard(b"type=read:id=q;eA==")
            ))]
        );

        // No `;` after the number: no metadata, so no type.
        let mut bare = Vec::new();
        handle_osc_kitty_clipboard(b"5522", &mut bare);
        assert_eq!(
            bare,
            [TerminalOutput::OscResponse(AnsiOscType::KittyClipboard(
                KittyClipboardParse::Unrecognised {
                    metadata: MetadataItems::AllPairs
                }
            ))]
        );
    }

    #[test]
    fn never_panics_on_arbitrary_bytes() {
        for len in 0..64usize {
            let input: Vec<u8> = (0..len)
                .map(|i| u8::try_from(i * 7 % 251).unwrap_or(0))
                .collect();
            let _ = parse_kitty_clipboard(&input);
        }
    }
}
