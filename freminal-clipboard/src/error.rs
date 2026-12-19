//! The clipboard error type.
//!
//! No variant carries clipboard text: clipboard contents are user data and an
//! error value is routinely logged, so the type is built to make leaking them
//! impossible rather than merely unlikely.

/// Why an operating-system clipboard call failed, without any clipboard
/// content or backend-supplied free text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BackendFailure {
    /// The selection is held by another party and could not be opened.
    #[error("the clipboard is held by another party")]
    Occupied,
    /// The text could not be converted to or from the platform format.
    #[error("the clipboard text could not be converted")]
    ConversionFailure,
    /// The selection has no content in the requested format.
    #[error("the clipboard has no content in the requested format")]
    ContentNotAvailable,
    /// Any other backend failure. The backend's own description is dropped
    /// deliberately: it is free text, and could in principle echo content.
    #[error("the clipboard backend failed")]
    Other,
}

/// A clipboard operation failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ClipboardError {
    /// The selection kind or operation is not available on this platform or
    /// compositor (for example PRIMARY on macOS and Windows).
    #[error("the selection is not supported here")]
    Unsupported,
    /// The backend could not be brought up (no operating-system clipboard, or
    /// the compositor offers no data-device manager).
    #[error("the clipboard backend is unavailable")]
    Unavailable,
    /// A copy needs the serial of a recent user input event and none has been
    /// seen yet.
    #[error("no input serial is available to authorise the copy")]
    NoSerial,
    /// A read received no data for too long and was abandoned: the selection's
    /// owner did not write, or stopped writing.
    #[error("the selection's owner stopped sending data")]
    TimedOut,
    /// The content cannot be carried by this backend: a text-only backend was
    /// given content with no plain-text form, or text that is not UTF-8.
    #[error("the content cannot be carried by this backend")]
    NotRepresentable,
    /// The selection's data is larger than the read limit, so it was not
    /// delivered: a prefix of a binary format is not a smaller copy of it.
    #[error("the selection's data is larger than the read limit")]
    TooLarge,
    /// The operating-system clipboard reported a failure.
    #[error("clipboard backend error: {0}")]
    Backend(BackendFailure),
}
