// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! GUI-originated terminal-to-application replies.
//!
//! Some replies to an application's query can only be produced by the GUI
//! thread: it alone knows the window position and size, the window title, the
//! system clipboard, and the fate of an OSC 99 notification. The GUI sends them
//! to the PTY thread as structured data ([`GuiReply`], carried by
//! [`InputEvent::Reply`](super::InputEvent::Reply)) rather than as pre-formatted
//! escape-sequence bytes, so the PTY thread frames them itself and honours the
//! application's S8C1T mode.
//!
//! The bodies the serialiser produces are byte-identical to the GUI's former
//! hand-formatted strings, minus their 7-bit framing.

use std::fmt;
use std::sync::Arc;

use freminal_common::buffer_states::kitty_clipboard::{ClipboardLocation, RequestTag};
use freminal_common::buffer_states::osc_terminator::OscTerminator;

/// Whether the window is minimized, as reported in answer to the `CSI 11 t`
/// window-state query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowStateReport {
    /// The window is not minimized. Serialised as `CSI 1 t`.
    Normal,
    /// The window is minimized (iconified). Serialised as `CSI 2 t`.
    Iconified,
}

/// Whether a closed OSC 99 notification's close was directly observed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Osc99CloseTracking {
    /// The close was directly observed. The report payload is empty.
    Tracked,
    /// The close could not be directly observed (platforms whose background
    /// thread cannot watch for a close event). The report payload is
    /// `untracked`.
    Untracked,
}

/// How a kitty clipboard write (`OSC 5522`) ended, as the `status` of its
/// reply.
///
/// The names are the protocol's own (`DONE` and the POSIX error codes it
/// borrows), so [`Self::as_str`] is the text on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KittyClipboardStatus {
    /// The clipboard took the data.
    Done,
    /// The data was malformed: bad base64, a bad MIME type, or a packet that
    /// was cut or over the cap.
    Einval,
    /// The selection does not exist here (PRIMARY on a host without it).
    Enosys,
    /// The security policy refuses the write.
    Eperm,
    /// The clipboard cannot carry a type that was written, or the backend
    /// failed.
    Eio,
    /// The write is over the terminal's size or type-count cap.
    Efbig,
    /// Another write from the pane is still waiting to be applied.
    Ebusy,
}

impl KittyClipboardStatus {
    /// The status as written after `status=`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Done => "DONE",
            Self::Einval => "EINVAL",
            Self::Enosys => "ENOSYS",
            Self::Eperm => "EPERM",
            Self::Eio => "EIO",
            Self::Efbig => "EFBIG",
            Self::Ebusy => "EBUSY",
        }
    }
}

/// One MIME type of a finished kitty clipboard read: its name and its bytes.
pub type KittyClipboardTypeData = (String, Arc<[u8]>);

/// How a kitty clipboard read (`OSC 5522`, `type=read`) ended.
///
/// The bytes are clipboard content, so `Debug` shows counts only.
#[derive(Clone, PartialEq, Eq)]
pub enum KittyClipboardReadOutcome {
    /// The bytes of the types that were read, in the order they were asked
    /// for. A type that is not on the selection, or was too large to read, is
    /// not here, so this can be empty.
    Types(Vec<KittyClipboardTypeData>),
    /// The MIME types the selection holds.
    List(Vec<String>),
    /// The read failed; the status is the error code to answer with.
    Error(KittyClipboardStatus),
}

impl fmt::Debug for KittyClipboardReadOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Types(types) => {
                let bytes = types
                    .iter()
                    .fold(0_usize, |sum, (_, data)| sum.saturating_add(data.len()));
                write!(f, "Types(<{} types, {bytes} bytes>)", types.len())
            }
            Self::List(names) => write!(f, "List(<{} types>)", names.len()),
            Self::Error(status) => f.debug_tuple("Error").field(status).finish(),
        }
    }
}

/// The MIME types a pasted selection holds, as a paste event reports them.
///
/// `Debug` shows the count only: the names describe what the user copied.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct KittyMimeListing(Vec<String>);

impl KittyMimeListing {
    /// A listing of `names`.
    #[must_use]
    pub const fn new(names: Vec<String>) -> Self {
        Self(names)
    }

    /// The names, in the order the selection offered them.
    #[must_use]
    pub fn names(&self) -> &[String] {
        &self.0
    }
}

impl fmt::Debug for KittyMimeListing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KittyMimeListing(<{} types>)", self.0.len())
    }
}

/// A reply that only the GUI thread can produce, destined for the application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuiReply {
    /// Window state report: `CSI 1 t` (normal) or `CSI 2 t` (iconified).
    WindowState(WindowStateReport),
    /// Window position report: `CSI 3 ; x ; y t`.
    WindowPosition {
        /// Horizontal position in pixels.
        x: usize,
        /// Vertical position in pixels.
        y: usize,
    },
    /// Window size report in pixels: `CSI 4 ; height ; width t`.
    WindowSizePixels {
        /// Height in pixels.
        height: usize,
        /// Width in pixels.
        width: usize,
    },
    /// Screen (root window) size report in pixels: `CSI 5 ; height ; width t`.
    ScreenSizePixels {
        /// Height in pixels.
        height: usize,
        /// Width in pixels.
        width: usize,
    },
    /// Icon label report: `OSC L <label> ST`.
    IconLabel(String),
    /// Window title report: `OSC l <title> ST`.
    WindowTitle(String),
    /// OSC 52 clipboard query answer:
    /// `OSC 52 ; <selection> ; <payload> <terminator>`.
    Clipboard {
        /// The selection parameter, echoed from the query (for example `c`).
        /// Boxed so the reply, with its terminator, stays within the size
        /// `InputEvent` is held to.
        selection: Box<str>,
        /// The clipboard contents, base64-encoded; empty when the read was
        /// denied.
        base64_payload: String,
        /// The terminator the query ended with, echoed so the answer ends
        /// with the same one.
        terminator: OscTerminator,
    },
    /// OSC 99 activation report: `OSC 99 ; i=<id> ; <button> ST`.
    Osc99Activation {
        /// The notification id; serialised as `0` when absent.
        id: Option<String>,
        /// The activated button; serialised as empty when absent (the whole
        /// notification was activated).
        button: Option<String>,
    },
    /// OSC 99 close report: `OSC 99 ; i=<id> : p=close ; [untracked] ST`.
    Osc99Closed {
        /// The notification id; serialised as `0` when absent.
        id: Option<String>,
        /// Whether the close was directly observed.
        tracking: Osc99CloseTracking,
    },
    /// OSC 99 alive report: `OSC 99 ; i=<id> : p=alive ; a,b ST`.
    Osc99Alive {
        /// The id of the `p=alive` request; serialised as `0` when absent.
        request_id: Option<String>,
        /// The ids of the notifications still live, comma-joined verbatim.
        live_ids: Vec<String>,
    },
    /// Kitty clipboard write answer: `OSC 5522 ; type=write:status=<S>[:id=<tag>] ST`.
    KittyClipboardWrite {
        /// The write's `id`, echoed when it had one.
        tag: Option<RequestTag>,
        /// How the write ended.
        status: KittyClipboardStatus,
    },
    /// Kitty clipboard read answer: the data, the listing or the error the
    /// read ended with.
    KittyClipboardData {
        /// The read's `id`, echoed when it had one.
        tag: Option<RequestTag>,
        /// How the read ended.
        outcome: KittyClipboardReadOutcome,
    },
    /// The user pasted into a pane that has paste events (`?5522`) on: the
    /// terminal reports the paste to the program as an unsolicited `OSC 5522`
    /// read answer carrying the types on `location`, and a one-time password
    /// the program can read them with, instead of sending text.
    ///
    /// The PTY thread issues the password; the GUI only knows what the
    /// selection holds. An empty listing is never sent: there is nothing to
    /// paste.
    KittyPasteEvent {
        /// The selection that was pasted from.
        location: ClipboardLocation,
        /// The types it holds.
        listing: KittyMimeListing,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_outcome_debug_shows_counts_and_never_content_or_names() {
        let types = KittyClipboardReadOutcome::Types(vec![
            ("secret/name".to_owned(), Arc::from(&b"hunter2"[..])),
            ("other/name".to_owned(), Arc::from(&b"abc"[..])),
        ]);
        let shown = format!("{types:?}");
        assert_eq!(shown, "Types(<2 types, 10 bytes>)");

        let list = KittyClipboardReadOutcome::List(vec!["secret/name".to_owned()]);
        assert_eq!(format!("{list:?}"), "List(<1 types>)");

        let reply = GuiReply::KittyClipboardData {
            tag: RequestTag::sanitise(b"zzq9"),
            outcome: types,
        };
        let shown = format!("{reply:?}");
        assert!(
            !shown.contains("hunter2") && !shown.contains("secret"),
            "{shown}"
        );
        assert!(!shown.contains("zzq9"), "{shown}");
    }

    #[test]
    fn a_paste_event_debug_shows_a_count_and_never_a_name() {
        let reply = GuiReply::KittyPasteEvent {
            location: ClipboardLocation::Primary,
            listing: KittyMimeListing::new(vec!["secret/name".to_owned(), "a/b".to_owned()]),
        };
        let shown = format!("{reply:?}");
        assert!(shown.contains("<2 types>"), "{shown}");
        assert!(!shown.contains("secret"), "{shown}");
    }

    #[test]
    fn an_error_outcome_names_its_status() {
        assert_eq!(
            format!(
                "{:?}",
                KittyClipboardReadOutcome::Error(KittyClipboardStatus::Enosys)
            ),
            "Error(Enosys)"
        );
    }
}
