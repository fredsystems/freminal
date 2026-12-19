//! Tests that touch the real macOS pasteboard.
//!
//! They replace whatever the developer has copied, so they do nothing unless
//! `FREMINAL_MACOS_CLIPBOARD_TEST=1` is set. They are one test on purpose:
//! the pasteboard is global, and separate tests would race each other.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::{
    BackendKind, Clipboard, ClipboardContent, ClipboardError, MimeType, ReadOutcome, ReadToken,
    SelectionKind,
};

const ENABLE_VARIABLE: &str = "FREMINAL_MACOS_CLIPBOARD_TEST";

/// How long a read may take to reach the completion queue.
const READ_WAIT: Duration = Duration::from_secs(5);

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
    let deadline = Instant::now() + READ_WAIT;
    loop {
        let mut done = clipboard.take_completed();
        if !done.is_empty() {
            assert_eq!(done.len(), 1, "one read was started");
            return done.remove(0).outcome;
        }
        assert!(Instant::now() < deadline, "the read never completed");
        std::thread::sleep(Duration::from_millis(5));
    }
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
fn the_real_pasteboard_round_trips_every_kind_of_content() {
    if std::env::var(ENABLE_VARIABLE).as_deref() != Ok("1") {
        eprintln!("skipped: set {ENABLE_VARIABLE}=1 to run against the real pasteboard");
        return;
    }
    let mut clipboard = Clipboard::macos(Box::new(|| {})).expect("the pasteboard is reachable");
    assert_eq!(clipboard.backend(), BackendKind::Macos);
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
    assert!(listed(&mut clipboard).contains(&"text/plain".to_owned()));
    assert_eq!(read_mime(&mut clipboard, "image/png"), ReadOutcome::Empty);

    // An image, with an alias that gets its own private type.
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

    // HTML and RTF have standard types.
    clipboard
        .set_content(
            SelectionKind::Clipboard,
            &content(
                &[("text/html", b"<b>bold</b>"), ("text/rtf", b"{\\rtf1}")],
                &[],
            ),
        )
        .expect("html and rtf are written");
    assert_eq!(
        read_mime(&mut clipboard, "text/html"),
        ReadOutcome::Bytes(Arc::from(&b"<b>bold</b>"[..]))
    );
    let names = listed(&mut clipboard);
    assert!(names.contains(&"text/html".to_owned()), "{names:?}");
    assert!(names.contains(&"text/rtf".to_owned()), "{names:?}");

    // A name no standard type has is written under the private type.
    clipboard
        .set_content(
            SelectionKind::Clipboard,
            &content(&[("application/x-freminal-test", b"\x00\x01\x02")], &[]),
        )
        .expect("an unknown type is written");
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

    // Dropping the clipboard ends its thread, and a new one starts cleanly.
    drop(clipboard);
    let mut again = Clipboard::macos(Box::new(|| {})).expect("a second backend starts");
    assert_eq!(
        read_mime(&mut again, "application/x-freminal-test"),
        ReadOutcome::Bytes(Arc::from(&b"\x00\x01\x02"[..]))
    );
}
