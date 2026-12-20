//! The Windows clipboard calls.
//!
//! Every operation opens the clipboard, does its work and closes it again
//! (the guard's drop), the way arboard does on Windows: the clipboard is
//! global, and holding it open blocks every other program. Only the safe
//! functions of `clipboard-win` are used. Which format a MIME type is, and
//! what may be written or read, is decided in `windows_formats`; this module
//! only carries those decisions out.
//!
//! Errors keep the operating-system code out of the returned value and log
//! it at `debug` level, which is the most that is ever said about one.

use std::sync::{Arc, Mutex, PoisonError};

use clipboard_win::{Clipboard as OpenClipboard, EnumFormats, ErrorCode, options, raw};

use crate::windows_formats::{
    CF_UNICODETEXT, HTML_FORMAT_NAME, MAX_LISTED_FORMATS, REGISTERED_FORMAT_FIRST,
    REGISTERED_FORMAT_LAST, RegistrationBudget, ResolvedPart, WindowsFormat, WritePart,
    check_read_size, format_for_mime, list_formats, open_failure_means_unreachable, plan_write,
    resolve_write_parts, strip_cf_html,
};
use crate::{BackendFailure, ClipboardContent, ClipboardError, MimeType, ReadOutcome};

/// How many times opening the clipboard is retried when another program holds
/// it, which is common and brief. Each retry waits a few milliseconds.
const OPEN_ATTEMPTS: usize = 5;

/// The names this process has registered, for as long as it runs: Windows
/// never releases a registered id.
static REGISTRATIONS: Mutex<RegistrationBudget> = Mutex::new(RegistrationBudget::new());

/// Logs an operating-system failure without anything but its code.
fn log_os_failure(what: &'static str, error: &ErrorCode) {
    tracing::debug!(
        os_code = error.raw_code(),
        what,
        "Windows clipboard call failed"
    );
}

/// Opens the clipboard, retrying briefly.
fn open() -> Result<OpenClipboard, ClipboardError> {
    OpenClipboard::new_attempts(OPEN_ATTEMPTS).map_err(|error| {
        log_os_failure("open", &error);
        ClipboardError::Backend(BackendFailure::Occupied)
    })
}

/// Whether the clipboard can be reached at all from this process.
///
/// Found by opening it, with the usual attempts, and closing it at once. It
/// cannot be reached when the window station refuses the open (access denied).
/// Any other failure, such as another program holding the clipboard, is a
/// problem of one operation and leaves the backend usable: later operations
/// report their own errors. The clipboard's sequence number is no guide: it is
/// zero in a session where nothing has been copied yet.
pub fn is_reachable() -> bool {
    match OpenClipboard::new_attempts(OPEN_ATTEMPTS) {
        Ok(_closed_on_drop) => true,
        Err(error) => {
            log_os_failure("probe", &error);
            !open_failure_means_unreachable(error.raw_code())
        }
    }
}

/// The id Windows reports for the registered format `name`, found among the
/// formats on the clipboard. The name is not registered, because registering
/// uses one of the session's few ids and a read names formats the clipboard
/// may not even hold.
fn find_registered(name: &str) -> Option<u32> {
    EnumFormats::new()
        .take(MAX_LISTED_FORMATS)
        .filter(|id| (REGISTERED_FORMAT_FIRST..=REGISTERED_FORMAT_LAST).contains(id))
        .find(|id| raw::format_name_big(*id).is_some_and(|found| found.eq_ignore_ascii_case(name)))
}

/// The bytes of the registered format `name`, `None` when the clipboard has
/// no such format or it holds no bytes.
fn read_registered(name: &str) -> Result<Option<Vec<u8>>, ClipboardError> {
    let Some(id) = find_registered(name) else {
        return Ok(None);
    };
    // Checked before anything is copied.
    let Some(size) = raw::size(id) else {
        return Ok(None);
    };
    check_read_size(size.get())?;
    let mut bytes = Vec::new();
    raw::get_vec(id, &mut bytes).map_err(|error| {
        log_os_failure("read", &error);
        ClipboardError::Backend(BackendFailure::Other)
    })?;
    Ok(Some(bytes))
}

/// The clipboard's `CF_UNICODETEXT` as UTF-8, `None` when there is none or it
/// cannot be converted. Not size-checked.
fn read_unicode_text() -> Option<Vec<u8>> {
    if !raw::is_format_avail(CF_UNICODETEXT) {
        return None;
    }
    let mut bytes = Vec::new();
    raw::get_string(&mut bytes).ok()?;
    Some(bytes)
}

/// Reads the clipboard's text, as arboard does on Windows: whatever
/// `CF_UNICODETEXT` holds, with no size limit. A clipboard without text is
/// [`ReadOutcome::Empty`].
pub fn read_text() -> ReadOutcome {
    let _open = match open() {
        Ok(open) => open,
        Err(error) => return ReadOutcome::Failed(error),
    };
    read_unicode_text().map_or(ReadOutcome::Empty, |bytes| {
        String::from_utf8(bytes).map_or(
            ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::ConversionFailure)),
            ReadOutcome::Text,
        )
    })
}

/// Lists the formats the clipboard holds as MIME types.
pub fn list_mimes() -> ReadOutcome {
    let _open = match open() {
        Ok(open) => open,
        Err(error) => return ReadOutcome::Failed(error),
    };
    let formats = EnumFormats::new().take(MAX_LISTED_FORMATS).map(|id| {
        let registered = (REGISTERED_FORMAT_FIRST..=REGISTERED_FORMAT_LAST).contains(&id);
        let name = if registered {
            raw::format_name_big(id)
        } else {
            None
        };
        (id, name)
    });
    ReadOutcome::MimeList(list_formats(formats))
}

/// Reads one format as bytes.
///
/// Text is `CF_UNICODETEXT` converted to UTF-8; HTML has its `CF_HTML` header
/// removed and is the whole document the header describes; anything else is
/// the bytes of its registered format. A format over the read limit fails
/// with [`ClipboardError::TooLarge`] and no bytes. A clipboard without the
/// format is [`ReadOutcome::Empty`].
pub fn read_mime(mime: &MimeType) -> ReadOutcome {
    let Some(format) = format_for_mime(mime) else {
        return ReadOutcome::Empty;
    };
    let _open = match open() {
        Ok(open) => open,
        Err(error) => return ReadOutcome::Failed(error),
    };
    let bytes = match &format {
        WindowsFormat::UnicodeText => read_capped_text(),
        WindowsFormat::Html => read_registered(HTML_FORMAT_NAME),
        WindowsFormat::Registered(name) => read_registered(name),
    };
    let bytes = match bytes {
        Ok(Some(bytes)) if !bytes.is_empty() => bytes,
        Ok(_) => return ReadOutcome::Empty,
        Err(error) => return ReadOutcome::Failed(error),
    };
    if format == WindowsFormat::Html {
        return strip_cf_html(&bytes).map_or(
            ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::ConversionFailure)),
            |html| ReadOutcome::Bytes(Arc::from(html)),
        );
    }
    ReadOutcome::Bytes(Arc::from(bytes))
}

/// The text for a MIME read: size-checked before it is converted.
fn read_capped_text() -> Result<Option<Vec<u8>>, ClipboardError> {
    if let Some(size) = raw::size(CF_UNICODETEXT) {
        check_read_size(size.get())?;
    }
    Ok(read_unicode_text())
}

/// Places one part on the clipboard, which is already open and emptied.
fn write_part(resolved: &ResolvedPart) -> Result<(), ()> {
    let result = match &resolved.part {
        WritePart::UnicodeText(text) => raw::set_string_with(text, options::NoClear),
        WritePart::Html(html) => raw::set_html(resolved.format, html),
        WritePart::Registered { data, .. } => raw::set_without_clear(resolved.format, data),
    };
    result.map_err(|error| log_os_failure("write", &error))
}

/// Replaces the clipboard's content with `content`.
///
/// The formats that map to a Windows format are placed (see
/// [`plan_write`]); the write succeeds when at least one was placed. Every
/// format is resolved, registering names as needed, before the clipboard is
/// emptied, so a write that cannot place anything leaves the clipboard as it
/// was.
///
/// # Errors
///
/// [`ClipboardError::NotRepresentable`] when nothing in `content` can be
/// placed, [`BackendFailure::Occupied`] when the clipboard cannot be opened,
/// and [`BackendFailure::Other`] when the operating system rejects every
/// format.
pub fn write_content(content: &ClipboardContent) -> Result<(), ClipboardError> {
    let parts = plan_write(content)?;
    let _open = open()?;
    let parts = REGISTRATIONS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .filter(parts, |name| find_registered(name).is_some());
    if parts.is_empty() {
        return Err(ClipboardError::NotRepresentable);
    }
    let parts = resolve_write_parts(parts, |name| {
        clipboard_win::register_format(name).map(std::num::NonZeroU32::get)
    });
    if parts.is_empty() {
        return Err(ClipboardError::Backend(BackendFailure::Other));
    }
    raw::empty().map_err(|error| {
        log_os_failure("empty", &error);
        ClipboardError::Backend(BackendFailure::Other)
    })?;
    let mut placed = 0usize;
    for part in &parts {
        if write_part(part).is_ok() {
            placed += 1;
        }
    }
    tracing::debug!(
        placed,
        total = parts.len(),
        "Windows clipboard write finished"
    );
    if placed == 0 {
        Err(ClipboardError::Backend(BackendFailure::Other))
    } else {
        Ok(())
    }
}
