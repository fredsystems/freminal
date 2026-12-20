//! Which names an X11 copy is offered under, how a request for one is
//! answered, and how a foreign selection's `TARGETS` list is read.
//!
//! Everything here is plain logic over strings and bytes, so it is tested
//! without an X server.

use std::sync::Arc;

use crate::formats::{fold_for_listing, utf8_to_latin1};
use crate::{ClipboardContent, MimeType, TEXT_PLAIN_READ_ORDER};

/// The spellings of plain text a copy with a plain-text form is offered
/// under, ahead of the content's own names: the three UTF-8 targets the
/// arboard backend has always offered, in its order, and the bare MIME form.
///
/// `STRING` and `TEXT` are deliberately not offered. ICCCM section 2.6.2
/// defines `STRING` as ISO Latin-1 and leaves the encoding of `TEXT` to the
/// owner, so offering the UTF-8 bytes under either name would mislabel them.
pub const OFFERED_TEXT_NAMES: [&str; 4] = [
    "UTF8_STRING",
    "text/plain;charset=utf-8",
    "text/plain;charset=UTF-8",
    "text/plain",
];

/// The most names one copy is offered under. Content arrives from a program
/// running in the terminal, so the number of atoms it can make the server
/// intern, and the size of the `TARGETS` answer, is bounded. A name past the
/// cap is not offered.
pub const MAX_OFFERED_NAMES: usize = 128;

/// The most atoms read from a foreign `TARGETS` list. Each is looked up by
/// name, so an owner that lists millions cannot make a read do millions of
/// round trips.
pub const MAX_LISTED_TARGETS: usize = 256;

/// Every name a copy of `content` is offered under, at most
/// [`MAX_OFFERED_NAMES`].
///
/// When the content has a plain-text form the [`OFFERED_TEXT_NAMES`] come
/// first, then the content's own entries and aliases, each name once.
pub fn offered_names(content: &ClipboardContent) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    if content.text_plain().is_some() {
        names.extend(OFFERED_TEXT_NAMES.iter().map(|name| (*name).to_owned()));
    }
    for mime in content.offered_types() {
        if !names.iter().any(|name| name == mime.as_str()) {
            names.push(mime.as_str().to_owned());
        }
    }
    names.truncate(MAX_OFFERED_NAMES);
    names
}

/// The bytes to serve for a request of `name`, or `None` when `content` is
/// not offered under that name.
///
/// A spelling of plain text is answered with the content's plain-text form,
/// whichever spelling it was stored under; any other name with its own entry,
/// or the entry its alias points at.
///
/// `STRING` is ISO Latin-1: the text is converted, and when it has a
/// character Latin-1 cannot carry the request is refused (`None`) rather than
/// answered with UTF-8 bytes the name does not describe. Every other spelling
/// of text is served as UTF-8, as stored.
pub fn bytes_to_serve(content: &ClipboardContent, name: &str) -> Option<Arc<[u8]>> {
    if !offered_names(content).iter().any(|offered| offered == name) {
        return None;
    }
    let mime = MimeType::new(name).ok()?;
    if mime.is_text_plain_spelling() {
        let text = content.text_plain()?;
        if name == "STRING" {
            return utf8_to_latin1(text).map(Arc::from);
        }
        Some(Arc::clone(text))
    } else {
        content.bytes_for(&mime).cloned()
    }
}

/// Whether a target name is a data format rather than a protocol atom such
/// as `TARGETS`, `TIMESTAMP`, `MULTIPLE`, `SAVE_TARGETS` or `DELETE`.
///
/// Formats are MIME names (they contain a `/`) and the legacy text atoms.
pub fn is_data_format(name: &str) -> bool {
    name.contains('/') || MimeType::new(name).is_ok_and(|mime| mime.is_text_plain_spelling())
}

/// The formats to list for a foreign selection's `TARGETS`: the data formats
/// only, every spelling of plain text folded to `text/plain`, each once, in
/// the order the owner gave them.
pub fn listing(targets: &[String]) -> Vec<MimeType> {
    fold_for_listing(
        targets
            .iter()
            .map(String::as_str)
            .filter(|name| is_data_format(name)),
    )
}

/// How the bytes of one text target are turned into text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decoding {
    /// UTF-8; bytes that are not valid UTF-8 are a failure.
    Utf8Strict,
    /// UTF-8, with invalid sequences replaced by U+FFFD.
    Utf8Lossy,
    /// ISO 8859-1: every byte is the character with the same code point.
    Latin1,
}

/// A text decoding that could not be applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidUtf8 {
    /// How many leading bytes were valid UTF-8.
    pub valid_up_to: usize,
}

impl Decoding {
    /// Decodes `bytes`. Only [`Decoding::Utf8Strict`] can fail.
    ///
    /// # Errors
    ///
    /// [`InvalidUtf8`] for strict UTF-8 that is not valid, with the length of
    /// its valid prefix.
    pub fn decode(self, bytes: Vec<u8>) -> Result<String, InvalidUtf8> {
        match self {
            Self::Utf8Strict => String::from_utf8(bytes).map_err(|error| InvalidUtf8 {
                valid_up_to: error.utf8_error().valid_up_to(),
            }),
            Self::Utf8Lossy => Ok(String::from_utf8_lossy(&bytes).into_owned()),
            Self::Latin1 => Ok(bytes.into_iter().map(char::from).collect()),
        }
    }
}

/// The targets a text read tries, in order, with how each is decoded. This is
/// the order and the decoding of the arboard backend's text read, so a text
/// paste behaves as it did: `STRING` is Latin-1, everything else strict UTF-8.
pub const TEXT_READ_ATTEMPTS: [(&str, Decoding); 6] = [
    ("UTF8_STRING", Decoding::Utf8Strict),
    ("text/plain;charset=utf-8", Decoding::Utf8Strict),
    ("text/plain;charset=UTF-8", Decoding::Utf8Strict),
    ("STRING", Decoding::Latin1),
    ("TEXT", Decoding::Utf8Strict),
    ("text/plain", Decoding::Utf8Strict),
];

/// What a read of one MIME type resolves to on a foreign selection: the name
/// to ask the owner for, and how to deliver what it sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MimeReadPlan {
    /// The name as the owner lists it.
    pub name: String,
    /// `Some` for a spelling of plain text, which is delivered as UTF-8;
    /// `None` for any other format, delivered as the owner sent it.
    pub decoding: Option<Decoding>,
}

/// Chooses what to ask the owner of a selection listing `offered` for, to
/// answer a read of `wanted`.
///
/// A spelling of plain text takes the first of [`TEXT_PLAIN_READ_ORDER`] the
/// owner lists (the charset in the MIME forms is matched without regard to
/// letter case, and the owner is asked under its own spelling); `STRING` and
/// `TEXT` are Latin-1. Any other name must be listed under exactly that name.
/// `None` when the owner cannot answer the read.
pub fn plan_mime_read(wanted: &MimeType, offered: &[String]) -> Option<MimeReadPlan> {
    if wanted.is_text_plain_spelling() {
        return TEXT_PLAIN_READ_ORDER.iter().find_map(|spelling| {
            offered
                .iter()
                .find(|name| name.eq_ignore_ascii_case(spelling))
                .map(|name| MimeReadPlan {
                    name: name.clone(),
                    decoding: Some(match *spelling {
                        "STRING" | "TEXT" => Decoding::Latin1,
                        _ => Decoding::Utf8Lossy,
                    }),
                })
        });
    }
    offered
        .iter()
        .find(|name| name.as_str() == wanted.as_str())
        .map(|name| MimeReadPlan {
            name: name.clone(),
            decoding: None,
        })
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

    fn names(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn text_is_offered_under_the_arboard_spellings_first() {
        let offered = offered_names(&content(&[("text/plain", b"hi")], &[]));
        assert_eq!(
            offered,
            [
                "UTF8_STRING",
                "text/plain;charset=utf-8",
                "text/plain;charset=UTF-8",
                "text/plain"
            ]
        );
    }

    #[test]
    fn other_formats_follow_the_text_names_without_duplicates() {
        let offered = offered_names(&content(
            &[("text/plain", b"hi"), ("image/png", b"png")],
            &[("image/x-png", "image/png"), ("UTF8_STRING", "text/plain")],
        ));
        assert_eq!(
            offered,
            [
                "UTF8_STRING",
                "text/plain;charset=utf-8",
                "text/plain;charset=UTF-8",
                "text/plain",
                "image/png",
                "image/x-png"
            ]
        );
    }

    #[test]
    fn content_without_text_offers_only_its_own_names() {
        let offered = offered_names(&content(&[("image/png", b"png")], &[]));
        assert_eq!(offered, ["image/png"]);
        assert!(
            !offered
                .iter()
                .any(|name| name == "STRING" || name == "TEXT")
        );
    }

    #[test]
    fn the_offered_names_are_capped() {
        let many: Vec<(String, Vec<u8>)> = (0..=MAX_OFFERED_NAMES)
            .map(|index| (format!("x/{index}"), vec![1]))
            .collect();
        let entries: Vec<(&str, &[u8])> = many
            .iter()
            .map(|(name, data)| (name.as_str(), data.as_slice()))
            .collect();
        let at_cap = content(&entries[..MAX_OFFERED_NAMES], &[]);
        assert_eq!(offered_names(&at_cap).len(), MAX_OFFERED_NAMES);
        let past_cap = content(&entries, &[]);
        assert_eq!(offered_names(&past_cap).len(), MAX_OFFERED_NAMES);
    }

    #[test]
    fn a_text_spelling_is_served_the_text_whatever_it_was_stored_as() {
        let held = content(&[("text/plain", b"hello")], &[]);
        for name in OFFERED_TEXT_NAMES {
            assert_eq!(
                bytes_to_serve(&held, name).as_deref(),
                Some(&b"hello"[..]),
                "{name}"
            );
        }
    }

    #[test]
    fn string_is_served_as_latin1_when_every_character_fits_and_refused_otherwise() {
        let fits = content(&[("STRING", "h\u{e9}llo".as_bytes())], &[]);
        assert_eq!(
            bytes_to_serve(&fits, "STRING").as_deref(),
            Some(&[b'h', 0xe9, b'l', b'l', b'o'][..])
        );
        assert_eq!(
            bytes_to_serve(&fits, "UTF8_STRING").as_deref(),
            Some("h\u{e9}llo".as_bytes()),
            "UTF-8 spellings are served as stored"
        );
        let wide = content(&[("STRING", "price \u{20ac}5".as_bytes())], &[]);
        assert_eq!(bytes_to_serve(&wide, "STRING"), None, "past U+00FF");
        assert_eq!(
            bytes_to_serve(&wide, "text/plain").as_deref(),
            Some("price \u{20ac}5".as_bytes())
        );
    }

    #[test]
    fn other_names_serve_their_entry_or_their_alias_target() {
        let held = content(&[("image/png", b"png")], &[("image/x-png", "image/png")]);
        assert_eq!(
            bytes_to_serve(&held, "image/png").as_deref(),
            Some(&b"png"[..])
        );
        assert_eq!(
            bytes_to_serve(&held, "image/x-png").as_deref(),
            Some(&b"png"[..])
        );
    }

    #[test]
    fn a_name_that_was_not_offered_is_refused() {
        let held = content(&[("text/plain", b"hello")], &[]);
        for name in ["STRING", "TEXT", "image/png", "TARGETS", ""] {
            assert!(bytes_to_serve(&held, name).is_none(), "{name}");
        }
    }

    #[test]
    fn protocol_atoms_are_not_data_formats() {
        for no in [
            "TARGETS",
            "TIMESTAMP",
            "MULTIPLE",
            "SAVE_TARGETS",
            "DELETE",
            "LENGTH",
            "COMPOUND_TEXT",
        ] {
            assert!(!is_data_format(no), "{no}");
        }
        for yes in [
            "image/png",
            "text/html",
            "UTF8_STRING",
            "STRING",
            "TEXT",
            "text/plain;charset=UTF-8",
        ] {
            assert!(is_data_format(yes), "{yes}");
        }
    }

    #[test]
    fn listing_skips_protocol_atoms_and_folds_text() {
        let listed = listing(&names(&[
            "TIMESTAMP",
            "TARGETS",
            "UTF8_STRING",
            "text/plain;charset=utf-8",
            "STRING",
            "image/png",
            "SAVE_TARGETS",
            "MULTIPLE",
            "text/html",
        ]));
        assert_eq!(
            listed,
            [mime("text/plain"), mime("image/png"), mime("text/html")]
        );
    }

    #[test]
    fn a_text_read_takes_the_first_spelling_in_the_documented_order() {
        let plan = |offered: &[&str]| plan_mime_read(&mime("text/plain"), &names(offered));
        assert_eq!(
            plan(&["STRING", "UTF8_STRING", "text/plain"]),
            Some(MimeReadPlan {
                name: "text/plain".to_owned(),
                decoding: Some(Decoding::Utf8Lossy)
            })
        );
        assert_eq!(
            plan(&["TEXT", "STRING", "UTF8_STRING"]).map(|p| p.name),
            Some("UTF8_STRING".to_owned())
        );
        assert_eq!(
            plan(&["TEXT", "STRING"]),
            Some(MimeReadPlan {
                name: "STRING".to_owned(),
                decoding: Some(Decoding::Latin1)
            })
        );
        assert_eq!(
            plan(&["TEXT"]),
            Some(MimeReadPlan {
                name: "TEXT".to_owned(),
                decoding: Some(Decoding::Latin1)
            })
        );
        assert_eq!(plan(&["image/png"]), None);
    }

    #[test]
    fn a_text_read_asks_under_the_owners_spelling_of_the_charset() {
        let plan = plan_mime_read(
            &mime("UTF8_STRING"),
            &names(&["image/png", "text/plain;charset=UTF-8"]),
        );
        assert_eq!(
            plan,
            Some(MimeReadPlan {
                name: "text/plain;charset=UTF-8".to_owned(),
                decoding: Some(Decoding::Utf8Lossy)
            })
        );
    }

    #[test]
    fn another_format_is_read_only_under_its_exact_name() {
        let offered = names(&["text/plain", "image/png"]);
        assert_eq!(
            plan_mime_read(&mime("image/png"), &offered),
            Some(MimeReadPlan {
                name: "image/png".to_owned(),
                decoding: None
            })
        );
        assert_eq!(plan_mime_read(&mime("image/x-png"), &offered), None);
        assert_eq!(plan_mime_read(&mime("image/PNG"), &offered), None);
    }

    #[test]
    fn the_text_attempts_start_with_utf8_string_and_decode_string_as_latin1() {
        assert_eq!(TEXT_READ_ATTEMPTS[0].0, "UTF8_STRING");
        for (name, decoding) in TEXT_READ_ATTEMPTS {
            let expected = if name == "STRING" {
                Decoding::Latin1
            } else {
                Decoding::Utf8Strict
            };
            assert_eq!(decoding, expected, "{name}");
        }
    }

    #[test]
    fn decodings_behave_as_documented() {
        assert_eq!(
            Decoding::Latin1.decode(vec![0x6e, 0x61, 0x69, 0xe9]),
            Ok("nai\u{e9}".to_owned())
        );
        assert_eq!(
            Decoding::Utf8Strict.decode("nai\u{e9}".as_bytes().to_vec()),
            Ok("nai\u{e9}".to_owned())
        );
        assert_eq!(
            Decoding::Utf8Strict.decode(vec![b'a', b'b', 0xff]),
            Err(InvalidUtf8 { valid_up_to: 2 })
        );
        assert_eq!(
            Decoding::Utf8Lossy.decode(vec![b'a', 0xff]),
            Ok("a\u{fffd}".to_owned())
        );
    }
}
