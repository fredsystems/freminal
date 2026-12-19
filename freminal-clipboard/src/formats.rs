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
