//! The platform-neutral half of the macOS clipboard backend.
//!
//! The macOS pasteboard names a format by a uniform type identifier (UTI), a
//! reverse-DNS string such as `public.png`. This module holds the rules that
//! connect MIME types to those identifiers, with every identifier a plain
//! string, so every rule is tested on every platform. The operating-system
//! calls live in the `macos` module, which is compiled on macOS only.
//!
//! | MIME type                   | Pasteboard type                          |
//! | --------------------------- | ---------------------------------------- |
//! | any spelling of text/plain  | `public.utf8-plain-text`                 |
//! | `text/html`                 | `public.html`                            |
//! | `text/rtf`                  | `public.rtf`                             |
//! | `image/png`                 | `public.png`                             |
//! | `image/tiff`                | `public.tiff`                            |
//! | `application/pdf`           | `com.adobe.pdf`                          |
//! | any other name              | `com.freminal.mime.` + the name, percent-encoded |
//!
//! The private form is reversible: only a name that encodes back to the same
//! string is listed, so one pasteboard type is one MIME type.

use std::sync::Arc;

use crate::formats::fold_for_listing;
use crate::{ClipboardContent, ClipboardError, MAX_MIME_TYPE_BYTES, MAX_WRITE_TYPES, MimeType};

/// The pasteboard type for UTF-8 plain text.
pub const UTI_PLAIN_TEXT: &str = "public.utf8-plain-text";

/// What precedes the percent-encoded MIME type in the private form.
pub const PRIVATE_PREFIX: &str = "com.freminal.mime.";

/// The MIME types with a standard pasteboard type besides plain text, as
/// `(MIME type, pasteboard type)`.
const STANDARD_TYPES: [(&str, &str); 5] = [
    ("text/html", "public.html"),
    ("text/rtf", "public.rtf"),
    ("image/png", "public.png"),
    ("image/tiff", "public.tiff"),
    ("application/pdf", "com.adobe.pdf"),
];

/// The most bytes one pasteboard-type read returns, the same bound the other
/// backends read under. A type larger than this fails the read with
/// [`ClipboardError::TooLarge`]: a prefix of a binary format is not a smaller
/// copy of it. Plain-text reads for a paste are not held to it, which is how
/// arboard has always behaved on macOS.
pub const MAX_MACOS_READ_BYTES: usize = 64 * 1024 * 1024;

/// The most pasteboard types a listing reads. The pasteboard's owner decides
/// how many types it offers; the listing stops after this many.
pub const MAX_LISTED_TYPES: usize = 1024;

/// The longest percent-encoded name that can decode to a valid MIME type:
/// every byte of a name at its longest, written as `%XX`.
const MAX_ENCODED_BYTES: usize = MAX_MIME_TYPE_BYTES * 3;

/// Whether `byte` is written as itself in the private form.
const fn is_unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~')
}

/// `name` percent-encoded: every byte that is not unreserved becomes `%` and
/// two upper-case hexadecimal digits.
fn percent_encode(name: &str) -> String {
    let mut encoded = String::with_capacity(name.len());
    for byte in name.bytes() {
        if is_unreserved(byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            for nibble in [byte >> 4, byte & 0x0F] {
                if let Some(digit) = char::from_digit(u32::from(nibble), 16) {
                    encoded.push(digit.to_ascii_uppercase());
                }
            }
        }
    }
    encoded
}

/// The value of one hexadecimal digit.
fn hex_value(byte: u8) -> Option<u8> {
    char::from(byte)
        .to_digit(16)
        .and_then(|value| u8::try_from(value).ok())
}

/// `encoded` percent-decoded, or `None` when it is longer than any valid
/// name can encode to, has a `%` not followed by two hexadecimal digits, or
/// does not decode to UTF-8.
fn percent_decode(encoded: &str) -> Option<String> {
    if encoded.len() > MAX_ENCODED_BYTES {
        return None;
    }
    let mut bytes = encoded.bytes();
    let mut decoded: Vec<u8> = Vec::with_capacity(encoded.len());
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = hex_value(bytes.next()?)?;
            let low = hex_value(bytes.next()?)?;
            decoded.push((high << 4) | low);
        } else {
            decoded.push(byte);
        }
    }
    String::from_utf8(decoded).ok()
}

/// The standard pasteboard type for `name`, other than plain text.
fn standard_uti(name: &str) -> Option<&'static str> {
    STANDARD_TYPES
        .iter()
        .find(|(mime, _)| mime.eq_ignore_ascii_case(name))
        .map(|(_, uti)| *uti)
}

/// The pasteboard type `mime` is written and read as.
#[must_use]
pub fn uti_for_mime(mime: &MimeType) -> String {
    if mime.is_text_plain_spelling() {
        return UTI_PLAIN_TEXT.to_owned();
    }
    standard_uti(mime.as_str()).map_or_else(
        || format!("{PRIVATE_PREFIX}{}", percent_encode(mime.as_str())),
        str::to_owned,
    )
}

/// The pasteboard types, other than [`UTI_PLAIN_TEXT`], that listing folds to
/// `text/plain`: another program may put text on the pasteboard under any of
/// them, and a read of text must find it there.
const FOREIGN_TEXT_TYPES: [&str; 5] = [
    "text/plain",
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "STRING",
    "TEXT",
];

/// The pasteboard types to try, in order, when reading `mime`.
///
/// That is [`uti_for_mime`]; for a spelling of plain text then each foreign
/// spelling listing folds to `text/plain` ([`FOREIGN_TEXT_TYPES`]), so the
/// text a listing reports can be read; and for a name with no standard type
/// the name itself, because a pasteboard type this backend did not write is
/// listed under its own identifier.
#[must_use]
pub fn read_candidates(mime: &MimeType) -> Vec<String> {
    let primary = uti_for_mime(mime);
    if mime.is_text_plain_spelling() {
        let mut candidates = vec![primary];
        candidates.extend(FOREIGN_TEXT_TYPES.iter().map(|name| (*name).to_owned()));
        return candidates;
    }
    if primary.starts_with(PRIVATE_PREFIX) {
        vec![primary, mime.as_str().to_owned()]
    } else {
        vec![primary]
    }
}

/// The MIME name the pasteboard type `uti` is listed under, or `None` when it
/// is not listed.
///
/// A standard type is listed as its MIME type; the private form is listed as
/// the name it encodes, when that name is valid, is written in its one
/// canonical encoding, and has no standard type of its own; any other type
/// is listed as its own identifier, when that is a valid MIME name.
#[must_use]
pub fn mime_for_listed_uti(uti: &str) -> Option<String> {
    if uti.eq_ignore_ascii_case(UTI_PLAIN_TEXT) {
        return Some("text/plain".to_owned());
    }
    if let Some((mime, _)) = STANDARD_TYPES
        .iter()
        .find(|(_, standard)| standard.eq_ignore_ascii_case(uti))
    {
        return Some((*mime).to_owned());
    }
    if let Some(encoded) = uti.strip_prefix(PRIVATE_PREFIX) {
        let name = percent_decode(encoded)?;
        let mime = MimeType::new(&name).ok()?;
        let reversible = percent_encode(&name) == encoded
            && !mime.is_text_plain_spelling()
            && standard_uti(&name).is_none();
        return reversible.then_some(name);
    }
    MimeType::new(uti).ok().map(|mime| mime.as_str().to_owned())
}

/// The formats to list for the pasteboard types `types`: every spelling of
/// text folded to `text/plain`, every unlisted type skipped, each name once
/// in first-seen order. Only the first [`MAX_LISTED_TYPES`] types are looked
/// at.
#[must_use]
pub fn list_types(types: impl IntoIterator<Item = String>) -> Vec<MimeType> {
    let names: Vec<String> = types
        .into_iter()
        .take(MAX_LISTED_TYPES)
        .filter_map(|uti| mime_for_listed_uti(&uti))
        .collect();
    fold_for_listing(names.iter().map(String::as_str))
}

/// Whether a type of `size` bytes may be read.
///
/// # Errors
///
/// [`ClipboardError::TooLarge`] when `size` is over [`MAX_MACOS_READ_BYTES`].
pub const fn check_read_size(size: usize) -> Result<(), ClipboardError> {
    if size > MAX_MACOS_READ_BYTES {
        Err(ClipboardError::TooLarge)
    } else {
        Ok(())
    }
}

/// One pasteboard type of a write, ready to place on the pasteboard.
#[derive(Clone, PartialEq, Eq)]
pub struct WritePart {
    /// The pasteboard type the bytes are placed under.
    pub uti: String,
    /// The type's bytes; UTF-8 for plain text.
    pub data: Arc<[u8]>,
}

// Hand-written so that logging a part never prints clipboard content.
impl std::fmt::Debug for WritePart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "WritePart({}, <{} bytes>)", self.uti, self.data.len())
    }
}

/// What a write places on the pasteboard: one part per pasteboard type, in
/// the order `content` offers them.
///
/// Names that map to the same pasteboard type (every text spelling, an alias
/// of an entry) place it once. A part that cannot be placed is skipped: text
/// that is not UTF-8, a non-text type with no bytes, and anything past
/// [`MAX_WRITE_TYPES`], which is the most a kitty clipboard write may carry.
///
/// # Errors
///
/// [`ClipboardError::NotRepresentable`] when nothing in `content` can be
/// placed.
pub fn plan_write(content: &ClipboardContent) -> Result<Vec<WritePart>, ClipboardError> {
    let mut parts: Vec<WritePart> = Vec::new();
    let mut skipped = 0usize;
    for name in content.offered_types() {
        let uti = uti_for_mime(&name);
        if parts.iter().any(|part| part.uti == uti) {
            continue;
        }
        let Some(bytes) = content.bytes_for(&name) else {
            continue;
        };
        if parts.len() >= MAX_WRITE_TYPES {
            skipped += 1;
            continue;
        }
        let placeable = if uti == UTI_PLAIN_TEXT {
            std::str::from_utf8(bytes).is_ok()
        } else {
            !bytes.is_empty()
        };
        if placeable {
            parts.push(WritePart {
                uti,
                data: Arc::clone(bytes),
            });
        } else {
            skipped += 1;
        }
    }
    if skipped > 0 {
        tracing::debug!(
            skipped,
            placed = parts.len(),
            "clipboard write skipped types"
        );
    }
    if parts.is_empty() {
        Err(ClipboardError::NotRepresentable)
    } else {
        Ok(parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mime(name: &str) -> MimeType {
        MimeType::new(name).expect("valid mime type")
    }

    fn content(entries: &[(&str, &[u8])], aliases: &[(&str, &str)]) -> ClipboardContent {
        ClipboardContent {
            entries: entries
                .iter()
                .map(|(name, data)| (mime(name), Arc::from(*data)))
                .collect(),
            aliases: aliases
                .iter()
                .map(|(alias, target)| (mime(alias), mime(target)))
                .collect(),
        }
    }

    #[test]
    fn every_text_spelling_maps_to_the_plain_text_type() {
        for name in [
            "text/plain",
            "text/plain;charset=utf-8",
            "TEXT/PLAIN",
            "UTF8_STRING",
            "STRING",
            "TEXT",
        ] {
            assert_eq!(uti_for_mime(&mime(name)), UTI_PLAIN_TEXT, "{name}");
        }
    }

    #[test]
    fn the_mime_to_type_table() {
        let cases = [
            ("text/html", "public.html"),
            ("Text/HTML", "public.html"),
            ("text/rtf", "public.rtf"),
            ("image/png", "public.png"),
            ("IMAGE/PNG", "public.png"),
            ("image/tiff", "public.tiff"),
            ("application/pdf", "com.adobe.pdf"),
            ("image/jpeg", "com.freminal.mime.image%2Fjpeg"),
            (
                "application/x-freminal+x",
                "com.freminal.mime.application%2Fx-freminal%2Bx",
            ),
        ];
        for (name, expected) in cases {
            assert_eq!(uti_for_mime(&mime(name)), expected, "{name}");
        }
    }

    #[test]
    fn the_type_to_mime_listing_table() {
        let cases = [
            ("public.utf8-plain-text", Some("text/plain")),
            ("PUBLIC.UTF8-PLAIN-TEXT", Some("text/plain")),
            ("public.html", Some("text/html")),
            ("public.rtf", Some("text/rtf")),
            ("public.png", Some("image/png")),
            ("public.tiff", Some("image/tiff")),
            ("com.adobe.pdf", Some("application/pdf")),
            ("com.freminal.mime.image%2Fjpeg", Some("image/jpeg")),
            // A foreign type with no mapping is listed as itself.
            ("public.jpeg", Some("public.jpeg")),
            ("dyn.ah62d4rv4ge81g6xy", Some("dyn.ah62d4rv4ge81g6xy")),
            // Not a valid MIME name, so not listed.
            ("has space", None),
            ("", None),
        ];
        for (uti, expected) in cases {
            assert_eq!(mime_for_listed_uti(uti).as_deref(), expected, "{uti:?}");
        }
    }

    #[test]
    fn every_private_name_round_trips() {
        let names = [
            "image/jpeg",
            "application/x-freminal",
            "a/b+c;d=e",
            "x/%25",
            "x/~-._",
            "weird\"name<>|\\^`{}",
            "no-slash",
            "%",
            "UPPER/Case",
        ];
        for name in names {
            let original = mime(name);
            let uti = uti_for_mime(&original);
            assert!(uti.starts_with(PRIVATE_PREFIX), "{name}");
            assert_eq!(
                mime_for_listed_uti(&uti).as_deref(),
                Some(name),
                "{name} via {uti}"
            );
        }
    }

    #[test]
    fn a_name_at_the_length_bound_round_trips_and_one_past_is_refused() {
        let longest = "a".repeat(MAX_MIME_TYPE_BYTES);
        let uti = uti_for_mime(&mime(&longest));
        assert_eq!(mime_for_listed_uti(&uti), Some(longest));

        // 256 escaped bytes decode to exactly the bound.
        let escaped = format!("{PRIVATE_PREFIX}{}", "%61".repeat(MAX_MIME_TYPE_BYTES));
        // The escape is not canonical for `a`, so it is refused too: only the
        // one encoding a name is written in is listed.
        assert_eq!(mime_for_listed_uti(&escaped), None);

        let all_escaped = "/".repeat(MAX_MIME_TYPE_BYTES);
        let uti = uti_for_mime(&mime(&all_escaped));
        assert_eq!(uti.len(), PRIVATE_PREFIX.len() + MAX_ENCODED_BYTES);
        assert_eq!(mime_for_listed_uti(&uti), Some(all_escaped));

        let too_long = format!("{PRIVATE_PREFIX}{}", "%2F".repeat(MAX_MIME_TYPE_BYTES + 1));
        assert_eq!(mime_for_listed_uti(&too_long), None);
        let too_long = format!("{PRIVATE_PREFIX}{}", "a".repeat(MAX_MIME_TYPE_BYTES + 1));
        assert_eq!(mime_for_listed_uti(&too_long), None);
        let huge = format!("{PRIVATE_PREFIX}{}", "a".repeat(100_000));
        assert_eq!(mime_for_listed_uti(&huge), None);
    }

    #[test]
    fn invalid_private_names_are_not_listed_even_as_themselves() {
        let cases = [
            "com.freminal.mime.",
            "com.freminal.mime.%",
            "com.freminal.mime.a%2",
            "com.freminal.mime.a%zz",
            "com.freminal.mime.a%G1",
            // Decodes to a space, a control byte, a non-ASCII byte, and
            // invalid UTF-8.
            "com.freminal.mime.a%20b",
            "com.freminal.mime.a%00b",
            "com.freminal.mime.a%C3%A9",
            "com.freminal.mime.a%FF",
            // Not the canonical encoding: lower-case hex, an escaped
            // unreserved byte, a raw reserved byte.
            "com.freminal.mime.image%2fjpeg",
            "com.freminal.mime.%69mage%2Fjpeg",
            "com.freminal.mime.image/jpeg",
            // Names that have their own standard type.
            "com.freminal.mime.image%2Fpng",
            "com.freminal.mime.text%2Fhtml",
            "com.freminal.mime.text%2Fplain",
            "com.freminal.mime.UTF8_STRING",
        ];
        for uti in cases {
            assert_eq!(mime_for_listed_uti(uti), None, "{uti}");
        }
    }

    #[test]
    fn percent_encoding_escapes_everything_but_unreserved() {
        assert_eq!(percent_encode("aZ09-._~"), "aZ09-._~");
        assert_eq!(percent_encode("a/b"), "a%2Fb");
        assert_eq!(percent_encode("\u{7f}"), "%7F");
        assert_eq!(percent_decode("a%2Fb").as_deref(), Some("a/b"));
        assert_eq!(percent_decode("a%2fb").as_deref(), Some("a/b"));
        assert_eq!(percent_decode("%"), None);
        assert_eq!(percent_decode("%4"), None);
        assert_eq!(percent_decode("%4G"), None);
        assert_eq!(percent_decode("%FF"), None);
    }

    #[test]
    fn a_read_tries_the_name_itself_only_when_it_has_no_standard_type() {
        assert_eq!(
            read_candidates(&mime("image/png")),
            ["public.png".to_owned()]
        );
        assert_eq!(
            read_candidates(&mime("public.jpeg")),
            [
                "com.freminal.mime.public.jpeg".to_owned(),
                "public.jpeg".to_owned()
            ]
        );
    }

    #[test]
    fn every_spelling_listing_folds_to_plain_text_is_a_read_candidate_after_the_native_type() {
        for spelling in FOREIGN_TEXT_TYPES {
            assert_eq!(
                list_types([spelling.to_owned()]),
                [mime("text/plain")],
                "{spelling} is listed as text"
            );
            let candidates = read_candidates(&mime("text/plain"));
            assert_eq!(candidates.first().map(String::as_str), Some(UTI_PLAIN_TEXT));
            assert!(
                candidates.iter().any(|c| c == spelling),
                "{spelling} is read: {candidates:?}"
            );
        }
        // Every other spelling of text reads the same candidates.
        assert_eq!(
            read_candidates(&mime("UTF8_STRING")),
            read_candidates(&mime("text/plain"))
        );
    }

    #[test]
    fn listing_folds_text_and_keeps_first_seen_order() {
        let listed = list_types(
            [
                "public.utf8-plain-text",
                "public.png",
                "public.utf8-plain-text",
                "com.adobe.pdf",
                "public.png",
                "has space",
                "com.freminal.mime.%",
                "com.freminal.mime.text%2Fplain%3Bcharset%3Dutf-8",
                "public.html",
            ]
            .map(str::to_owned),
        );
        assert_eq!(
            listed,
            [
                mime("text/plain"),
                mime("image/png"),
                mime("application/pdf"),
                mime("text/html")
            ]
        );
        assert_eq!(list_types([]), Vec::<MimeType>::new());
    }

    #[test]
    fn a_foreign_text_spelling_is_folded_to_plain_text() {
        let listed =
            list_types(["text/plain;charset=utf-8", "public.utf8-plain-text"].map(str::to_owned));
        assert_eq!(listed, [mime("text/plain")]);
    }

    #[test]
    fn a_listing_stops_after_the_type_cap() {
        let cap = u32::try_from(MAX_LISTED_TYPES).expect("the cap fits");
        let beyond = (0..=cap).map(|n| {
            if n == cap {
                "public.last".to_owned()
            } else {
                format!("x.{n}")
            }
        });
        let listed = list_types(beyond);
        assert_eq!(listed.len(), MAX_LISTED_TYPES);
        assert!(!listed.contains(&mime("public.last")));
        let exact = (0..cap).map(|n| format!("x.{n}"));
        assert_eq!(list_types(exact).len(), MAX_LISTED_TYPES);
    }

    #[test]
    fn the_read_size_cap_holds_at_the_cap_and_one_past() {
        assert_eq!(check_read_size(0), Ok(()));
        assert_eq!(check_read_size(MAX_MACOS_READ_BYTES), Ok(()));
        assert_eq!(
            check_read_size(MAX_MACOS_READ_BYTES + 1),
            Err(ClipboardError::TooLarge)
        );
        assert_eq!(MAX_MACOS_READ_BYTES, 64 * 1024 * 1024);
    }

    fn part(uti: &str, data: &[u8]) -> WritePart {
        WritePart {
            uti: uti.to_owned(),
            data: Arc::from(data),
        }
    }

    #[test]
    fn a_write_places_text_once_under_every_spelling() {
        let both = content(
            &[("UTF8_STRING", b"hello"), ("image/png", b"png")],
            &[("text/plain", "UTF8_STRING")],
        );
        assert_eq!(
            plan_write(&both),
            Ok(vec![
                part(UTI_PLAIN_TEXT, b"hello"),
                part("public.png", b"png")
            ])
        );
    }

    #[test]
    fn an_alias_of_an_image_is_placed_once() {
        let aliased = content(&[("image/png", b"png")], &[("IMAGE/PNG", "image/png")]);
        assert_eq!(plan_write(&aliased).expect("representable").len(), 1);
    }

    #[test]
    fn a_write_maps_standard_and_private_names() {
        let mixed = content(
            &[
                ("text/html", b"<b>x</b>"),
                ("application/x-thing", b"\x00\x01"),
            ],
            &[],
        );
        assert_eq!(
            plan_write(&mixed),
            Ok(vec![
                part("public.html", b"<b>x</b>"),
                part("com.freminal.mime.application%2Fx-thing", b"\x00\x01"),
            ])
        );
    }

    #[test]
    fn unrepresentable_parts_are_skipped_and_nothing_left_is_an_error() {
        let bad_text = content(&[("text/plain", &[0xff, 0xfe]), ("image/png", b"png")], &[]);
        assert_eq!(plan_write(&bad_text).expect("the image remains").len(), 1);

        let empty_format = content(&[("image/png", b"")], &[]);
        assert_eq!(
            plan_write(&empty_format),
            Err(ClipboardError::NotRepresentable)
        );
        let bad_only = content(&[("text/plain", &[0xff])], &[]);
        assert_eq!(plan_write(&bad_only), Err(ClipboardError::NotRepresentable));
        assert_eq!(
            plan_write(&ClipboardContent::default()),
            Err(ClipboardError::NotRepresentable)
        );
    }

    #[test]
    fn an_empty_text_is_still_a_text_write() {
        assert_eq!(
            plan_write(&ClipboardContent::from_text("")),
            Ok(vec![part(UTI_PLAIN_TEXT, b"")])
        );
    }

    #[test]
    fn a_later_valid_text_spelling_replaces_an_invalid_first_one() {
        let two = content(&[("STRING", &[0xff]), ("UTF8_STRING", b"ok")], &[]);
        assert_eq!(plan_write(&two), Ok(vec![part(UTI_PLAIN_TEXT, b"ok")]));
    }

    #[test]
    fn a_write_places_at_most_the_type_cap() {
        let names: Vec<String> = (0..=MAX_WRITE_TYPES).map(|n| format!("x/{n}")).collect();
        let many = ClipboardContent {
            entries: names
                .iter()
                .map(|name| (mime(name), Arc::from(&b"d"[..])))
                .collect(),
            aliases: Vec::new(),
        };
        assert_eq!(
            plan_write(&many).expect("representable").len(),
            MAX_WRITE_TYPES
        );
        let exact = ClipboardContent {
            entries: many.entries.iter().take(MAX_WRITE_TYPES).cloned().collect(),
            aliases: Vec::new(),
        };
        assert_eq!(
            plan_write(&exact).expect("representable").len(),
            MAX_WRITE_TYPES
        );
    }

    #[test]
    fn debug_of_a_write_part_never_shows_content() {
        let shown = format!("{:?}", part(UTI_PLAIN_TEXT, b"hunter2"));
        assert_eq!(shown, "WritePart(public.utf8-plain-text, <7 bytes>)");
        assert!(!shown.contains("hunter2"), "{shown}");
    }
}
