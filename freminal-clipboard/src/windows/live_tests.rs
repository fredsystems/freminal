//! Tests that touch the real Windows clipboard.
//!
//! They replace whatever the developer has copied, so they do nothing unless
//! `FREMINAL_WINDOWS_CLIPBOARD_TEST=1` is set. They are one test on purpose:
//! the clipboard is global, and separate tests would race each other.

use std::sync::Arc;

use crate::{
    BackendKind, Clipboard, ClipboardContent, ClipboardError, MimeType, ReadOutcome, ReadToken,
    SelectionKind,
};

const ENABLE_VARIABLE: &str = "FREMINAL_WINDOWS_CLIPBOARD_TEST";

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

/// Runs one read to completion and returns its outcome.
fn outcome(
    clipboard: &mut Clipboard,
    start: impl FnOnce(&mut Clipboard, ReadToken),
) -> ReadOutcome {
    start(clipboard, ReadToken(1));
    let mut done = clipboard.take_completed();
    assert_eq!(done.len(), 1, "a Windows read completes at once");
    done.remove(0).outcome
}

fn read_mime(clipboard: &mut Clipboard, name: &str) -> ReadOutcome {
    outcome(clipboard, |clipboard, token| {
        clipboard.request_mime(SelectionKind::Clipboard, &mime(name), token);
    })
}

fn listed(clipboard: &mut Clipboard) -> Vec<String> {
    let ReadOutcome::MimeList(types) = outcome(clipboard, |clipboard, token| {
        clipboard.request_mime_list(SelectionKind::Clipboard, token);
    }) else {
        panic!("a listing answers with a list");
    };
    types.iter().map(|name| name.as_str().to_owned()).collect()
}

#[test]
fn the_real_clipboard_round_trips_every_kind_of_content() {
    if std::env::var(ENABLE_VARIABLE).as_deref() != Ok("1") {
        eprintln!("skipped: set {ENABLE_VARIABLE}=1 to run against the real clipboard");
        return;
    }
    let mut clipboard = Clipboard::windows(Box::new(|| {})).expect("the clipboard is reachable");
    assert_eq!(clipboard.backend(), BackendKind::Windows);
    assert!(!clipboard.supports(SelectionKind::Primary));
    assert!(clipboard.supports(SelectionKind::Clipboard));

    // Text.
    clipboard
        .set_text(SelectionKind::Clipboard, "h\u{e9}llo \u{1f980}".to_owned())
        .expect("text is written");
    assert_eq!(
        outcome(&mut clipboard, |clipboard, token| {
            clipboard.request_text(SelectionKind::Clipboard, token);
        }),
        ReadOutcome::Text("h\u{e9}llo \u{1f980}".to_owned())
    );
    assert_eq!(
        read_mime(&mut clipboard, "UTF8_STRING"),
        ReadOutcome::Bytes(Arc::from("h\u{e9}llo \u{1f980}".as_bytes()))
    );
    assert_eq!(listed(&mut clipboard), ["text/plain"]);
    assert_eq!(read_mime(&mut clipboard, "image/png"), ReadOutcome::Empty);

    // An image, with an alias that gets its own format.
    let png: &[u8] = b"\x89PNG\r\n\x1a\nnot really an image";
    clipboard
        .set_content(
            SelectionKind::Clipboard,
            &content(
                &[("image/png", png)],
                &[("image/x-freminal-alias", "image/png")],
            ),
        )
        .expect("an image is written");
    assert_eq!(
        read_mime(&mut clipboard, "image/png"),
        ReadOutcome::Bytes(Arc::from(png))
    );
    assert_eq!(
        read_mime(&mut clipboard, "image/x-freminal-alias"),
        ReadOutcome::Bytes(Arc::from(png))
    );
    let names = listed(&mut clipboard);
    assert!(names.contains(&"image/png".to_owned()), "{names:?}");
    assert!(
        names.contains(&"image/x-freminal-alias".to_owned()),
        "{names:?}"
    );

    // HTML comes back as the whole document of its CF_HTML header.
    clipboard
        .set_content(
            SelectionKind::Clipboard,
            &content(&[("text/html", b"<b>bold</b>")], &[]),
        )
        .expect("html is written");
    let ReadOutcome::Bytes(html) = read_mime(&mut clipboard, "text/html") else {
        panic!("html is read back");
    };
    let html = String::from_utf8(html.to_vec()).expect("html is UTF-8");
    assert!(html.starts_with("<html>"), "{html}");
    assert!(html.contains("<b>bold</b>"), "{html}");
    assert!(listed(&mut clipboard).contains(&"text/html".to_owned()));

    // A name no standard format has is registered under that name.
    clipboard
        .set_content(
            SelectionKind::Clipboard,
            &content(&[("application/x-freminal-test", b"\x00\x01\x02")], &[]),
        )
        .expect("an unknown format is written");
    assert_eq!(
        read_mime(&mut clipboard, "application/x-freminal-test"),
        ReadOutcome::Bytes(Arc::from(&b"\x00\x01\x02"[..]))
    );
    assert!(listed(&mut clipboard).contains(&"application/x-freminal-test".to_owned()));

    // There is no PRIMARY selection, and unrepresentable content is refused.
    assert_eq!(
        clipboard.set_text(SelectionKind::Primary, "x".to_owned()),
        Err(ClipboardError::Unsupported)
    );
    assert_eq!(
        outcome(&mut clipboard, |clipboard, token| {
            clipboard.request_text(SelectionKind::Primary, token);
        }),
        ReadOutcome::Unsupported
    );
    assert_eq!(
        clipboard.set_content(SelectionKind::Clipboard, &ClipboardContent::default()),
        Err(ClipboardError::NotRepresentable)
    );
}
