//! Format-name rules shared by the backends that carry any MIME type.

use crate::MimeType;

/// The formats to list for `names`, with every spelling of plain text
/// reported as `text/plain`. A name that is not a valid [`MimeType`] is
/// skipped, and each name appears once, in first-seen order.
pub fn fold_for_listing<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<MimeType> {
    let mut listed: Vec<MimeType> = Vec::new();
    for name in names {
        let Ok(mime) = MimeType::new(name) else {
            continue;
        };
        let mime = if mime.is_text_plain_spelling() {
            MimeType::text_plain()
        } else {
            mime
        };
        if !listed.contains(&mime) {
            listed.push(mime);
        }
    }
    listed
}

/// The ISO 8859-1 bytes of the UTF-8 `text`, or `None` when `text` is not
/// UTF-8 or has a character past U+00FF, which Latin-1 cannot carry.
///
/// The X11 atom `STRING` is Latin-1 (ICCCM section 2.6.2), so text served under
/// that name is converted, and a request whose text does not fit is refused:
/// sending the UTF-8 bytes under that name would mislabel them, and replacing
/// a character would change what the program copied.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn utf8_to_latin1(text: &[u8]) -> Option<Vec<u8>> {
    std::str::from_utf8(text)
        .ok()?
        .chars()
        .map(|c| u8::try_from(u32::from(c)).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mime(name: &str) -> MimeType {
        MimeType::new(name).expect("valid mime type")
    }

    #[test]
    fn listing_folds_every_text_spelling_to_text_plain_once() {
        let listed = fold_for_listing([
            "text/plain;charset=utf-8",
            "UTF8_STRING",
            "STRING",
            "TEXT",
            "text/plain",
            "image/png",
        ]);
        assert_eq!(listed, [mime("text/plain"), mime("image/png")]);
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn latin1_conversion_carries_ascii_and_the_latin1_supplement_and_refuses_the_rest() {
        assert_eq!(utf8_to_latin1(b"abc"), Some(b"abc".to_vec()));
        assert_eq!(
            utf8_to_latin1("h\u{e9}llo \u{ff}".as_bytes()),
            Some(vec![b'h', 0xe9, b'l', b'l', b'o', b' ', 0xff])
        );
        assert_eq!(utf8_to_latin1("\u{100}".as_bytes()), None, "past U+00FF");
        assert_eq!(utf8_to_latin1("a\u{20ac}".as_bytes()), None, "euro sign");
        assert_eq!(utf8_to_latin1(&[0xff, 0xfe]), None, "not UTF-8");
        assert_eq!(utf8_to_latin1(b""), Some(Vec::new()));
    }

    #[test]
    fn listing_skips_invalid_names_and_keeps_first_seen_order() {
        let long = "a".repeat(crate::MAX_MIME_TYPE_BYTES + 1);
        let listed = fold_for_listing([
            "image/png",
            "",
            "has space",
            long.as_str(),
            "text/html",
            "image/png",
        ]);
        assert_eq!(listed, [mime("image/png"), mime("text/html")]);
        assert_eq!(fold_for_listing([]), Vec::<MimeType>::new());
    }
}
