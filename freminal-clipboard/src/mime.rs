//! MIME types and multi-format clipboard content.
//!
//! A [`MimeType`] names one format a selection can be offered in, and a
//! [`ClipboardContent`] is what a write offers: the bytes for each format plus
//! aliases that point one name at another format's bytes. A backend that can
//! only carry text maps `text/plain` (under any of its common spellings) onto
//! its text API and ignores the rest.

use std::fmt;
use std::sync::Arc;

/// The longest MIME type name accepted, in bytes. A name arrives from a
/// program running in the terminal, so it is bounded.
pub const MAX_MIME_TYPE_BYTES: usize = 256;

/// The spellings a read of `text/plain` tries, in order.
///
/// Selection owners disagree about how to name plain text: modern ones offer
/// the MIME form with a charset, older X11 clients offer the legacy atoms.
/// Trying the UTF-8 forms first means the text is not re-decoded from a
/// lossy encoding when a better one is on offer.
pub const TEXT_PLAIN_READ_ORDER: [&str; 5] = [
    "text/plain;charset=utf-8",
    "text/plain",
    "UTF8_STRING",
    "STRING",
    "TEXT",
];

/// Why a string is not a valid [`MimeType`]. No variant carries the string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InvalidMimeType {
    /// The name is empty.
    #[error("the MIME type is empty")]
    Empty,
    /// The name is longer than [`MAX_MIME_TYPE_BYTES`].
    #[error("the MIME type is too long")]
    TooLong,
    /// The name has a byte that is not a printable, non-space ASCII character.
    #[error("the MIME type has an invalid byte")]
    InvalidByte,
}

/// The name of a clipboard format, such as `text/plain` or `image/png`.
///
/// A name is 1 to [`MAX_MIME_TYPE_BYTES`] bytes of printable ASCII with no
/// space. A program running in the terminal chooses it, so it is untrusted
/// text: `Debug` shows the length only, and no log line prints the name.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct MimeType(Box<str>);

impl fmt::Debug for MimeType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MimeType(<{} bytes>)", self.0.len())
    }
}

impl MimeType {
    /// Validates and wraps `name`.
    ///
    /// # Errors
    ///
    /// [`InvalidMimeType`] when `name` is empty, longer than
    /// [`MAX_MIME_TYPE_BYTES`], or has a byte outside `0x21..=0x7E`.
    pub fn new(name: &str) -> Result<Self, InvalidMimeType> {
        if name.is_empty() {
            return Err(InvalidMimeType::Empty);
        }
        if name.len() > MAX_MIME_TYPE_BYTES {
            return Err(InvalidMimeType::TooLong);
        }
        if !name.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(InvalidMimeType::InvalidByte);
        }
        Ok(Self(name.into()))
    }

    /// The plain-text type, `text/plain`.
    #[must_use]
    pub fn text_plain() -> Self {
        Self("text/plain".into())
    }

    /// The name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether this name is one of the spellings of plain text: `text/plain`,
    /// `text/plain;charset=utf-8` (any letter case), `UTF8_STRING`, `STRING`
    /// or `TEXT`.
    #[must_use]
    pub fn is_text_plain_spelling(&self) -> bool {
        let name = self.as_str();
        name.eq_ignore_ascii_case("text/plain")
            || name.eq_ignore_ascii_case("text/plain;charset=utf-8")
            || matches!(name, "UTF8_STRING" | "STRING" | "TEXT")
    }
}

/// What a write offers: the bytes of each format, and aliases.
///
/// An alias pair is `(alias, target)`: the name `alias` is offered with the
/// bytes of the entry named `target`.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct ClipboardContent {
    /// The formats offered, each with its bytes.
    pub entries: Vec<(MimeType, Arc<[u8]>)>,
    /// `(alias, target)` pairs.
    pub aliases: Vec<(MimeType, MimeType)>,
}

// Hand-written so that logging content never prints bytes.
impl fmt::Debug for ClipboardContent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let total: usize = self.entries.iter().map(|(_, bytes)| bytes.len()).sum();
        f.debug_struct("ClipboardContent")
            .field("entries", &self.entries.len())
            .field("bytes", &total)
            .field("aliases", &self.aliases.len())
            .finish()
    }
}

impl ClipboardContent {
    /// Content with one entry, `text/plain`, holding `text`.
    #[must_use]
    pub fn from_text(text: &str) -> Self {
        Self {
            entries: vec![(MimeType::text_plain(), Arc::from(text.as_bytes()))],
            aliases: Vec::new(),
        }
    }

    /// The plain-text form as a string, when there is one and it is valid
    /// UTF-8.
    #[must_use]
    pub fn text_plain_str(&self) -> Option<&str> {
        self.text_plain()
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
    }

    /// The bytes offered under `mime`: its own entry, else the entry an alias
    /// of that name points at.
    #[must_use]
    pub fn bytes_for(&self, mime: &MimeType) -> Option<&Arc<[u8]>> {
        self.entries
            .iter()
            .find(|(name, _)| name == mime)
            .map(|(_, bytes)| bytes)
            .or_else(|| {
                self.aliases
                    .iter()
                    .filter(|(alias, _)| alias == mime)
                    .find_map(|(_, target)| {
                        self.entries
                            .iter()
                            .find(|(name, _)| name == target)
                            .map(|(_, bytes)| bytes)
                    })
            })
    }

    /// Every name this content is offered under: entries, then aliases, each
    /// name once, in first-seen order.
    #[must_use]
    pub fn offered_types(&self) -> Vec<MimeType> {
        let mut offered: Vec<MimeType> = Vec::new();
        let names = self
            .entries
            .iter()
            .map(|(name, _)| name)
            .chain(self.aliases.iter().map(|(alias, _)| alias));
        for name in names {
            if !offered.contains(name) {
                offered.push(name.clone());
            }
        }
        offered
    }

    /// The plain-text bytes: the first entry, then the first alias, whose name
    /// is a spelling of `text/plain`, resolved through aliases.
    #[must_use]
    pub fn text_plain(&self) -> Option<&Arc<[u8]>> {
        self.offered_types()
            .iter()
            .filter(|name| name.is_text_plain_spelling())
            .find_map(|name| self.bytes_for(name))
    }
}

/// How much of a clipboard's content a backend can carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MimeSupport {
    /// Only plain text: other formats are dropped on a write and never
    /// listed on a read.
    TextOnly,
    /// Any format.
    AnyMime,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mime(name: &str) -> MimeType {
        MimeType::new(name).expect("valid mime type")
    }

    fn bytes(data: &[u8]) -> Arc<[u8]> {
        Arc::from(data)
    }

    #[test]
    fn a_name_of_the_maximum_length_is_valid() {
        assert!(MimeType::new(&"a".repeat(MAX_MIME_TYPE_BYTES)).is_ok());
    }

    #[test]
    fn a_name_one_byte_too_long_is_rejected() {
        assert_eq!(
            MimeType::new(&"a".repeat(MAX_MIME_TYPE_BYTES + 1)),
            Err(InvalidMimeType::TooLong)
        );
    }

    #[test]
    fn an_empty_name_is_rejected() {
        assert_eq!(MimeType::new(""), Err(InvalidMimeType::Empty));
    }

    #[test]
    fn spaces_controls_delete_and_non_ascii_are_rejected() {
        for bad in [
            "text/ plain",
            "a\tb",
            "a\nb",
            "a\u{0}b",
            "a\u{7f}b",
            "text/\u{e9}",
        ] {
            assert_eq!(
                MimeType::new(bad),
                Err(InvalidMimeType::InvalidByte),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn the_text_spellings_are_recognised() {
        for yes in [
            "text/plain",
            "text/plain;charset=utf-8",
            "text/plain;charset=UTF-8",
            "UTF8_STRING",
            "STRING",
            "TEXT",
        ] {
            assert!(mime(yes).is_text_plain_spelling(), "{yes}");
        }
        for no in [
            "text/html",
            "image/png",
            "text/plain;charset=latin1",
            "string",
        ] {
            assert!(!mime(no).is_text_plain_spelling(), "{no}");
        }
    }

    #[test]
    fn the_read_order_names_are_all_valid_text_spellings() {
        for name in TEXT_PLAIN_READ_ORDER {
            assert!(mime(name).is_text_plain_spelling(), "{name}");
        }
    }

    #[test]
    fn bytes_resolve_directly_and_through_an_alias() {
        let content = ClipboardContent {
            entries: vec![(mime("image/png"), bytes(b"png"))],
            aliases: vec![(mime("image/x-png"), mime("image/png"))],
        };
        assert_eq!(
            content.bytes_for(&mime("image/png")).map(|b| b.to_vec()),
            Some(b"png".to_vec())
        );
        assert_eq!(
            content.bytes_for(&mime("image/x-png")).map(|b| b.to_vec()),
            Some(b"png".to_vec())
        );
        assert!(content.bytes_for(&mime("text/html")).is_none());
    }

    #[test]
    fn an_alias_to_a_missing_entry_resolves_to_nothing() {
        let content = ClipboardContent {
            entries: Vec::new(),
            aliases: vec![(mime("a/b"), mime("c/d"))],
        };
        assert!(content.bytes_for(&mime("a/b")).is_none());
    }

    #[test]
    fn offered_types_lists_entries_then_aliases_without_duplicates() {
        let content = ClipboardContent {
            entries: vec![
                (mime("text/plain"), bytes(b"x")),
                (mime("image/png"), bytes(b"p")),
            ],
            aliases: vec![
                (mime("UTF8_STRING"), mime("text/plain")),
                (mime("text/plain"), mime("text/plain")),
            ],
        };
        let names: Vec<String> = content
            .offered_types()
            .iter()
            .map(|name| name.as_str().to_owned())
            .collect();
        assert_eq!(names, ["text/plain", "image/png", "UTF8_STRING"]);
    }

    #[test]
    fn text_plain_prefers_an_entry_and_falls_back_to_an_alias() {
        let direct = ClipboardContent {
            entries: vec![(mime("STRING"), bytes(b"abc"))],
            aliases: Vec::new(),
        };
        assert_eq!(
            direct.text_plain().map(|b| b.to_vec()),
            Some(b"abc".to_vec())
        );

        let aliased = ClipboardContent {
            entries: vec![(mime("text/x-custom"), bytes(b"def"))],
            aliases: vec![(mime("text/plain"), mime("text/x-custom"))],
        };
        assert_eq!(
            aliased.text_plain().map(|b| b.to_vec()),
            Some(b"def".to_vec())
        );

        let none = ClipboardContent {
            entries: vec![(mime("image/png"), bytes(b"p"))],
            aliases: Vec::new(),
        };
        assert!(none.text_plain().is_none());
    }

    #[test]
    fn debug_of_content_shows_counts_and_never_bytes() {
        let content = ClipboardContent {
            entries: vec![(mime("text/plain"), bytes(b"hunter2"))],
            aliases: vec![(mime("TEXT"), mime("text/plain"))],
        };
        let shown = format!("{content:?}");
        assert!(!shown.contains("hunter2"), "{shown}");
        assert!(shown.contains('7'), "{shown}");
    }

    #[test]
    fn debug_of_a_name_and_of_its_content_shows_lengths_only() {
        let name = mime("x-marker/type");
        let shown = format!("{name:?}");
        assert!(!shown.contains("x-marker"), "{shown}");
        assert!(shown.contains("13 bytes"), "{shown}");

        let content = ClipboardContent {
            entries: vec![(name.clone(), bytes(b"MARKERDATA"))],
            aliases: vec![(mime("x-marker/alias"), name)],
        };
        let shown = format!("{content:?}");
        assert!(!shown.contains("x-marker"), "{shown}");
        assert!(!shown.contains("MARKERDATA"), "{shown}");
    }
}
