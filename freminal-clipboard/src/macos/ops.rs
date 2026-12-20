//! The macOS pasteboard calls.
//!
//! Only the functions of `objc2-app-kit` and `objc2-foundation` that safe
//! code can call are used: the pasteboard types are named by strings made
//! here, not by the `NSPasteboardType*` statics, which safe code cannot read.
//! Which pasteboard type a MIME type is, and what may be written or read, is
//! decided in `macos_formats`; this module only carries those decisions out,
//! on the pasteboard the worker thread holds.
//!
//! The caller wraps each operation in an autorelease pool. Errors keep the
//! operating-system detail out of the returned value: the pasteboard reports
//! none beyond success or failure.

use std::sync::Arc;

use objc2_app_kit::NSPasteboard;
use objc2_foundation::{NSData, NSString};

use crate::macos_formats::{
    MAX_LISTED_TYPES, UTI_PLAIN_TEXT, check_read_size, list_types, plan_write, read_candidates,
};
use crate::{BackendFailure, ClipboardContent, ClipboardError, MimeType, ReadOutcome};

/// Reads the pasteboard's text, as arboard does on macOS: the first
/// pasteboard item that holds a string, with no size limit. A pasteboard
/// without text is [`ReadOutcome::Empty`].
pub fn read_text(pasteboard: &NSPasteboard) -> ReadOutcome {
    // Not `stringForType` on the pasteboard itself: that joins the strings of
    // every item, where arboard has always read the first.
    let Some(items) = pasteboard.pasteboardItems() else {
        return ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::Other));
    };
    let text_type = NSString::from_str(UTI_PLAIN_TEXT);
    for item in items.to_vec() {
        if let Some(string) = item.stringForType(&text_type) {
            return ReadOutcome::Text(string.to_string());
        }
    }
    ReadOutcome::Empty
}

/// Lists the types the pasteboard holds as MIME types.
pub fn list_mimes(pasteboard: &NSPasteboard) -> ReadOutcome {
    let types: Vec<String> = pasteboard.types().map_or_else(Vec::new, |types| {
        types
            .to_vec()
            .into_iter()
            .take(MAX_LISTED_TYPES)
            .map(|uti| uti.to_string())
            .collect()
    });
    ReadOutcome::MimeList(list_types(types))
}

/// Reads one type as bytes.
///
/// The first of the type's pasteboard types (see [`read_candidates`]) that
/// holds data is read. A type over the read limit fails with
/// [`ClipboardError::TooLarge`] before any of it is copied. A pasteboard
/// without the type, or holding no bytes of it, is [`ReadOutcome::Empty`].
pub fn read_mime(pasteboard: &NSPasteboard, mime: &MimeType) -> ReadOutcome {
    for uti in read_candidates(mime) {
        let Some(data) = pasteboard.dataForType(&NSString::from_str(&uti)) else {
            continue;
        };
        if let Err(error) = check_read_size(data.len()) {
            return ReadOutcome::Failed(error);
        }
        let bytes = data.to_vec();
        if !bytes.is_empty() {
            return ReadOutcome::Bytes(Arc::from(bytes));
        }
    }
    ReadOutcome::Empty
}

/// Replaces the pasteboard's content with `content`.
///
/// The types that can be placed are written (see [`plan_write`]), one by
/// `clearContents` followed by one `setData:forType:` each; the write
/// succeeds when at least one was placed. `declareTypes:owner:` is not used:
/// it is not callable from safe code, and its lazy-provider form has no use
/// here.
///
/// # Errors
///
/// [`ClipboardError::NotRepresentable`] when nothing in `content` can be
/// placed, and [`BackendFailure::Other`] when the pasteboard rejects every
/// type.
pub fn write_content(
    pasteboard: &NSPasteboard,
    content: &ClipboardContent,
) -> Result<(), ClipboardError> {
    let parts = plan_write(content)?;
    pasteboard.clearContents();
    let mut placed = 0usize;
    for part in &parts {
        let uti = NSString::from_str(&part.uti);
        let data = NSData::with_bytes(&part.data);
        if pasteboard.setData_forType(Some(&data), &uti) {
            placed += 1;
        }
    }
    tracing::debug!(
        placed,
        total = parts.len(),
        "macOS clipboard write finished"
    );
    if placed == 0 {
        Err(ClipboardError::Backend(BackendFailure::Other))
    } else {
        Ok(())
    }
}
