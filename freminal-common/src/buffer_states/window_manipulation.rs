// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::num::NonZeroUsize;

use thiserror::Error;

use super::osc99_notification::{Notification99Data, Osc99ControlKind};

/// Category of a desktop/in-app notification.
///
/// Determines which routing policy in `[notifications]` applies and which
/// toast styling the GUI uses when surfacing the notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationKind {
    /// Free-form text from an OSC 9 / OSC 777 sequence.
    OscText,
    /// A shell command finished (OSC 133 D).
    CommandFinished,
    /// An error-category notification.
    Error,
}

/// Which window labels a title-stack save or restore (`CSI 22 ; Ps t` /
/// `CSI 23 ; Ps t`) acts on.
///
/// xterm ctlseqs: Ps = 0 saves or restores the icon name and the window title,
/// Ps = 1 the icon name only, Ps = 2 the window title only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleStackTarget {
    /// Ps = 0: the icon name and the window title.
    Both,
    /// Ps = 1: the icon name only.
    IconName,
    /// Ps = 2: the window title only.
    WindowTitle,
}

impl TitleStackTarget {
    /// Whether this target includes the icon name.
    #[must_use]
    pub const fn includes_icon_name(self) -> bool {
        matches!(self, Self::Both | Self::IconName)
    }

    /// Whether this target includes the window title.
    #[must_use]
    pub const fn includes_window_title(self) -> bool {
        matches!(self, Self::Both | Self::WindowTitle)
    }
}

/// One dimension of an XTWINOPS resize request: the height or width of
/// `CSI 4 ; height ; width t` (pixels), or the rows or columns of
/// `CSI 8 ; rows ; columns t` and DECSLPP `CSI Ps t` (character cells).
///
/// xterm (charproc.c `window_ops` and `RequestResize`) reads an omitted size
/// with `optional_param`, which keeps the current size on that axis, and an
/// explicit 0 as the display's size on that axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeExtent {
    /// The parameter was omitted or empty: keep the window's current size on
    /// this axis.
    KeepCurrent,
    /// The parameter was 0: use the display's size on this axis.
    Display,
    /// An explicit size, in pixels for `CSI 4` and in cells otherwise.
    Exact(NonZeroUsize),
}

impl ResizeExtent {
    /// The extent an XTWINOPS size parameter names: `None` (omitted or empty)
    /// keeps the current size, 0 is the display's size, anything else exact.
    #[must_use]
    pub const fn from_param(param: Option<usize>) -> Self {
        match param {
            None => Self::KeepCurrent,
            Some(value) => match NonZeroUsize::new(value) {
                None => Self::Display,
                Some(exact) => Self::Exact(exact),
            },
        }
    }
}

/// Most requested paths a file-transfer consent request carries; the rest are
/// counted in [`RequestedPaths::overflow`], not carried.
pub const MAX_CONSENT_PATHS: usize = 16;

/// Most bytes of one requested path a consent request carries.
pub const MAX_CONSENT_PATH_BYTES: usize = 256;

/// Most bytes of the program-supplied name a clipboard consent request carries.
pub const MAX_CONSENT_NAME_BYTES: usize = 128;

/// Identity of one consent request, allocated by the emulator that asks.
///
/// Ids are per emulator, so two panes may ask with the same id; the GUI keys a
/// request by the pane it came from as well.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConsentId(u64);

impl ConsentId {
    /// The id with raw value `value`.
    #[must_use]
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// The raw value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Whether the prompt may offer to allow the same kind of request for the
/// rest of the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionChoice {
    /// The prompt offers "allow for this session".
    Offered,
    /// The prompt offers only allow and deny.
    NotOffered,
}

/// Text a program supplied, shown to the user as the program's claim: control
/// characters are removed and the length is capped when it is built, so
/// nothing later has to remember to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedText(String);

impl ClaimedText {
    /// A requested path: sanitised and capped at [`MAX_CONSENT_PATH_BYTES`].
    #[must_use]
    pub fn path(raw: &str) -> Self {
        Self::capped(raw, MAX_CONSENT_PATH_BYTES)
    }

    /// A program-supplied name: sanitised and capped at
    /// [`MAX_CONSENT_NAME_BYTES`].
    #[must_use]
    pub fn name(raw: &str) -> Self {
        Self::capped(raw, MAX_CONSENT_NAME_BYTES)
    }

    fn capped(raw: &str, max_bytes: usize) -> Self {
        let mut text = String::new();
        for c in raw.chars().filter(|c| !c.is_control()) {
            if text.len().saturating_add(c.len_utf8()) > max_bytes {
                break;
            }
            text.push(c);
        }
        Self(text)
    }

    /// The text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The paths a receive-direction file-transfer request names, capped in count
/// and in bytes per path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestedPaths {
    paths: Vec<ClaimedText>,
    overflow: usize,
}

impl RequestedPaths {
    /// The first [`MAX_CONSENT_PATHS`] of `paths`, each capped; the rest are
    /// counted, not carried.
    #[must_use]
    pub fn new<I, S>(paths: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut kept = Vec::new();
        let mut overflow = 0_usize;
        for path in paths {
            if kept.len() < MAX_CONSENT_PATHS {
                kept.push(ClaimedText::path(path.as_ref()));
            } else {
                overflow = overflow.saturating_add(1);
            }
        }
        Self {
            paths: kept,
            overflow,
        }
    }

    /// The carried paths.
    #[must_use]
    pub fn paths(&self) -> &[ClaimedText] {
        &self.paths
    }

    /// How many requested paths were not carried.
    #[must_use]
    pub const fn overflow(&self) -> usize {
        self.overflow
    }
}

/// Which way a file-transfer session moves data, as the terminal sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferDirection {
    /// The program sends files to this computer. The prompt opens before any
    /// file is named, so none are carried.
    Send,
    /// The program asks to read these files from this computer.
    Receive(RequestedPaths),
}

/// What a clipboard request does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardOperation {
    /// The program reads the clipboard.
    Read,
    /// The program writes the clipboard.
    Write,
}

/// Which selection a clipboard request targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardLocation {
    /// The regular clipboard.
    Clipboard,
    /// The primary selection.
    Primary,
}

/// What a protocol consent request asks permission for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConsentProtocol {
    /// A file-transfer session.
    FileTransfer {
        /// Which way data moves.
        direction: TransferDirection,
    },
    /// A clipboard read or write.
    Clipboard {
        /// Read or write.
        operation: ClipboardOperation,
        /// Which selection.
        location: ClipboardLocation,
        /// The program-supplied name, if it gave one.
        name: Option<ClaimedText>,
    },
}

impl ConsentProtocol {
    /// A send-direction file-transfer request.
    #[must_use]
    pub const fn file_send() -> Self {
        Self::FileTransfer {
            direction: TransferDirection::Send,
        }
    }

    /// A receive-direction file-transfer request for `paths`.
    #[must_use]
    pub fn file_receive<I, S>(paths: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self::FileTransfer {
            direction: TransferDirection::Receive(RequestedPaths::new(paths)),
        }
    }

    /// A clipboard request; `name` is sanitised and capped.
    #[must_use]
    pub fn clipboard(
        operation: ClipboardOperation,
        location: ClipboardLocation,
        name: Option<&str>,
    ) -> Self {
        Self::Clipboard {
            operation,
            location,
            name: name.map(ClaimedText::name),
        }
    }

    /// Heap bytes the request holds while queued: its path and name text.
    #[must_use]
    pub fn payload_bytes(&self) -> usize {
        match self {
            Self::FileTransfer {
                direction: TransferDirection::Send,
            } => 0,
            Self::FileTransfer {
                direction: TransferDirection::Receive(paths),
            } => paths
                .paths()
                .iter()
                .fold(0_usize, |sum, path| sum.saturating_add(path.as_str().len())),
            Self::Clipboard { name, .. } => name.as_ref().map_or(0, |name| name.as_str().len()),
        }
    }
}

/// How the user answered a protocol consent request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsentDecision {
    /// Allow this request.
    Allowed,
    /// Allow this request and, as the request offered, the same kind for the
    /// rest of the session. The emulator owns any allow-list.
    AllowedForSession,
    /// Refuse.
    Denied,
}

/// Errors produced when converting a raw `(Ps1, Ps2, Ps3)` XTWINOPS parameter
/// triple into a [`WindowManipulation`].
#[derive(Debug, Error, Eq, PartialEq, Clone)]
pub enum WindowManipulationError {
    /// The parameter triple did not match any known XTWINOPS command.
    #[error("unrecognized XTWINOPS command: ({command}, {param_ps2}, {param_ps3})")]
    UnrecognizedCommand {
        /// Primary command code (`Ps1`).
        command: usize,
        /// Second parameter (`Ps2`).
        param_ps2: usize,
        /// Third parameter (`Ps3`).
        param_ps3: usize,
    },
}

/// Window manipulation commands (XTWINOPS / xterm CSI Ps ; Ps ; Ps t).
///
/// This enum covers two categories:
///
/// **Viewport operations** (fully implemented) — forwarded to the egui
/// viewport via `send_viewport_cmd()` by the GUI's `handle_window_manipulation`
/// function:
/// - De-iconify / minimize, move, resize, raise/lower, maximize/restore,
///   enter/exit/toggle full-screen.
/// - Title-bar set/save/restore stack.
///
/// **Report queries** (implemented) — routing is split between two sites:
/// - **GUI-side** (`handle_window_manipulation`): `ReportWindowState`,
///   `ReportWindowPosition*`, `ReportWindowSizeInPixels`,
///   `ReportRootWindowSizeInPixels`, `ReportIconLabel`, `ReportTitle` — the
///   GUI measures viewport geometry and sends a typed reply that the PTY
///   thread frames.
/// - **PTY-side** (`TerminalHandler::handle_window_manipulation`):
///   `ReportWindowTextAreaSizeInPixels`, `ReportCharacterSizeInPixels`,
///   `ReportTerminalSizeInCharacters`, `ReportRootWindowSizeInCharacters` —
///   handled synchronously on the PTY thread so that responses arrive in the
///   same batch as DA1.
///
/// **OSC 52 clipboard** (fully implemented) — handled in
/// `handle_window_manipulation` via dedicated match arms:
/// - `SetClipboard` copies decoded text to the system clipboard via
///   `ui.ctx().copy_text()`.
/// - `QueryClipboard` is answered with the clipboard text, base64-encoded and
///   capped, when `[security] allow_clipboard_read` permits it. The read is
///   asynchronous, so the reply is sent when the text arrives; an empty or
///   unreadable clipboard answers with an empty payload. With the option off
///   (the default) the PTY thread answers it at once with an empty payload,
///   in stream order, and forwards `ClipboardReadDenied` so the GUI can show
///   a toast.
///
/// **Intentional stubs / no-ops:**
/// - `RaiseWindowToTopOfStackingOrder`, `LowerWindowToBottomOfStackingOrder`,
///   `RefreshWindow` — these have no meaningful egui equivalent and are
///   silently accepted (the PTY application rarely depends on them).
/// - `ResizeWindowToLinesAndColumns` — implemented but the row/column to
///   pixel calculation uses `font_width` / `font_height` from the snapshot,
///   so it may be off by one on high-DPI displays until the metrics path is
///   pixel-perfect.
#[allow(clippy::module_name_repetitions)]
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum WindowManipulation {
    DeIconifyWindow,
    MinimizeWindow,
    MoveWindow(usize, usize),
    /// `CSI 4 ; height ; width t`: resize the window, in pixels.
    ResizeWindow {
        /// The requested height.
        height: ResizeExtent,
        /// The requested width.
        width: ResizeExtent,
    },
    RaiseWindowToTopOfStackingOrder,
    LowerWindowToBottomOfStackingOrder,
    RefreshWindow,
    /// `CSI 8 ; rows ; columns t`, and DECSLPP `CSI Ps t` with Ps >= 24
    /// (Ps rows, current columns: xterm `window_ops` calls
    /// `RequestResize(xw, code, -1, True)`): resize the window to a number of
    /// character cells.
    ResizeWindowToLinesAndColumns {
        /// The requested number of rows.
        rows: ResizeExtent,
        /// The requested number of columns.
        columns: ResizeExtent,
    },
    MaximizeWindow,
    RestoreNonMaximizedWindow,
    NotFullScreen,
    FullScreen,
    ToggleFullScreen,
    ReportWindowState,
    ReportWindowPositionWholeWindow,
    ReportWindowPositionTextArea,
    /// `CSI 14 ; 2 t`: the OS window's inner size in physical pixels.
    /// Answered by the GUI, which owns the window.
    ReportWindowSizeInPixels,
    /// `CSI 14 t`, `CSI 14 ; 0 t`, `CSI 14 ; 1 t`: the pane's text area in
    /// pixels (rows x cell height by columns x cell width). Answered on the
    /// PTY thread from the handler's grid and cell size.
    ReportWindowTextAreaSizeInPixels,
    /// `CSI 15 t`: the screen (monitor) size in physical pixels. Answered by
    /// the GUI.
    ReportRootWindowSizeInPixels,
    ReportCharacterSizeInPixels,
    ReportTerminalSizeInCharacters,
    ReportRootWindowSizeInCharacters,
    /// `CSI 20 t`: report the icon name (`OSC L <label> ST`).
    ReportIconLabel,
    /// `CSI 21 t`: report the window title (`OSC l <label> ST`).
    ReportTitle,
    /// OSC 2 (and OSC 0, after [`Self::SetIconName`]): set the window title.
    SetTitleBarText(String),
    /// OSC 1 (and OSC 0, before [`Self::SetTitleBarText`]): set the icon name.
    /// The icon name is not displayed; it is stored for `CSI 20 t` and the
    /// title stack.
    SetIconName(String),
    /// `CSI 22 ; Ps t`: push the labels `Ps` names onto the title stack.
    SaveWindowTitleToStack(TitleStackTarget),
    /// `CSI 23 ; Ps t`: pop the title stack and restore the labels `Ps` names.
    RestoreWindowTitleFromStack(TitleStackTarget),
    /// OSC 52 clipboard set: selection name + decoded content.
    SetClipboard(String, String),
    /// OSC 52 clipboard query that policy permits: selection name.  The GUI
    /// should read the clipboard and respond with
    /// `OSC 52 ; <sel> ; <base64> ST`.
    QueryClipboard(String),
    /// OSC 52 clipboard query that policy denied. The PTY thread has already
    /// sent the empty reply, in stream order; the GUI is told only so it can
    /// show the "read blocked" toast, and it sends nothing.
    ClipboardReadDenied,
    /// Terminal bell (BEL, `\x07`).
    ///
    /// Forwarded to the GUI so it can trigger a visual bell indicator
    /// and/or mark the originating tab as having an unacknowledged bell.
    Bell,
    /// Desktop/in-app notification request (OSC 9 / OSC 777).
    ///
    /// Forwarded to the GUI so it can route the notification to an in-app
    /// toast and/or the system notification daemon per the `[notifications]`
    /// config.  `source` records which OSC sequence produced this
    /// notification, so the GUI can honour the per-source
    /// `notifications.osc_9` / `notifications.osc_777` enable toggles.
    /// `title` is `None` for OSC 9 and `Some` for OSC 777 when a title is
    /// present.
    Notification {
        /// The notification category, selecting the routing policy.
        kind: NotificationKind,
        /// Which OSC sequence produced this notification.
        source: crate::buffer_states::osc::OscNotifySource,
        /// The notification title, if any.
        title: Option<String>,
        /// The notification body text.
        body: String,
    },
    /// Stateful desktop notification request (OSC 99).
    ///
    /// The stateful sibling of `Notification` (OSC 9/777). Carries the full
    /// OSC 99 metadata superset in a [`Box<Notification99Data>`] to avoid
    /// inflating the enum's in-memory size.  The boxed struct's fields are
    /// primitive "shells" populated from the typed `Osc99Command`
    /// parser; domain enums for urgency/occasion/action live in
    /// that parser, not here.  Transported via the `WindowCommand` channel
    /// (not the snapshot) and rendered by the GUI.
    Notification99(Box<Notification99Data>),
    /// OSC 99 app→terminal control sequence (`p=close` / `p=alive`).
    ///
    /// Routed distinctly from display notifications: it drives close
    /// reconciliation or the alive-id list reply rather than a banner. The
    /// capability query `p=?` is never carried here: it is answered on the PTY
    /// thread from the host capabilities and does not reach the
    /// GUI, so it never becomes an `Osc99Control`.
    Osc99Control {
        /// Notification id (`i=`) the control refers to. Mandatory: an
        /// id-less `p=close` / `p=alive` is a no-op that never leaves the PTY
        /// thread.
        id: String,
        /// Which control payload type this is.
        kind: Osc99ControlKind,
    },
    /// OSC 99 icon priming: icon bytes transmitted under a `g=` cache key by
    /// a notification that has no title and no body, so nothing is displayed
    /// (kitty caches the icon before it checks for text).
    ///
    /// The GUI stores the bytes in its `g=` icon cache, where a later
    /// notification that names the same `g=` key without transmitting the
    /// bytes finds them. The cache bounds its own size.
    Osc99CacheIcon {
        /// The cache key (`g=`), sanitised. Never empty.
        key: String,
        /// The icon image bytes (`p=icon`, base64-decoded). Never empty.
        data: Vec<u8>,
    },
    /// A program asks the user's permission for a protocol action (a file
    /// transfer or a clipboard access).
    ///
    /// The GUI queues a prompt in the window that owns the pane and answers
    /// with an `InputEvent` decision carrying the same id. Replies are
    /// produced from it, so it travels in the Report class.
    RequestConsent {
        /// The emulator's id for this request.
        id: ConsentId,
        /// What is being asked.
        protocol: ConsentProtocol,
        /// Whether the prompt may offer "allow for this session".
        session: SessionChoice,
    },
    /// The program no longer needs the answer to request `id` (it cancelled,
    /// or a newer request replaced it). The GUI removes the prompt, queued or
    /// shown, without answering it and without a toast.
    WithdrawConsent(ConsentId),
}

impl TryFrom<(usize, usize, usize)> for WindowManipulation {
    type Error = WindowManipulationError;

    fn try_from(
        (command, param_ps2, param_ps3): (usize, usize, usize),
    ) -> Result<Self, WindowManipulationError> {
        match (command, param_ps2, param_ps3) {
            (1, _, _) => Ok(Self::DeIconifyWindow),
            (2, _, _) => Ok(Self::MinimizeWindow),
            (3, x, y) => Ok(Self::MoveWindow(x, y)),
            // xterm ctlseqs: `CSI 4 ; height ; width t`.
            (4, height, width) => Ok(Self::ResizeWindow {
                height: ResizeExtent::from_param(Some(height)),
                width: ResizeExtent::from_param(Some(width)),
            }),
            (5, _, _) => Ok(Self::RaiseWindowToTopOfStackingOrder),
            (6, _, _) => Ok(Self::LowerWindowToBottomOfStackingOrder),
            (7, _, _) => Ok(Self::RefreshWindow),
            (8, rows, columns) => Ok(Self::ResizeWindowToLinesAndColumns {
                rows: ResizeExtent::from_param(Some(rows)),
                columns: ResizeExtent::from_param(Some(columns)),
            }),
            (9, 1, _) => Ok(Self::MaximizeWindow),
            (9, 0, _) => Ok(Self::RestoreNonMaximizedWindow),
            (10, 0, _) => Ok(Self::NotFullScreen),
            (10, 1, _) => Ok(Self::FullScreen),
            (10, 2, _) => Ok(Self::ToggleFullScreen),
            (11, _, _) => Ok(Self::ReportWindowState),
            (13, 0 | 1, _) => Ok(Self::ReportWindowPositionWholeWindow),
            (13, 2, 0) => Ok(Self::ReportWindowPositionTextArea),
            // xterm ctlseqs: `CSI 14 t` (and `14;0`, `14;1`) is the text area,
            // `CSI 14 ; 2 t` the whole window.
            (14, 0 | 1, _) => Ok(Self::ReportWindowTextAreaSizeInPixels),
            (14, 2, _) => Ok(Self::ReportWindowSizeInPixels),
            (15, _, _) => Ok(Self::ReportRootWindowSizeInPixels),
            (16, _, _) => Ok(Self::ReportCharacterSizeInPixels),
            (18, _, _) => Ok(Self::ReportTerminalSizeInCharacters),
            (19, _, _) => Ok(Self::ReportRootWindowSizeInCharacters),
            (20, _, _) => Ok(Self::ReportIconLabel),
            (21, _, _) => Ok(Self::ReportTitle),
            (22, 0, _) => Ok(Self::SaveWindowTitleToStack(TitleStackTarget::Both)),
            (22, 1, _) => Ok(Self::SaveWindowTitleToStack(TitleStackTarget::IconName)),
            (22, 2, _) => Ok(Self::SaveWindowTitleToStack(TitleStackTarget::WindowTitle)),
            (23, 0, _) => Ok(Self::RestoreWindowTitleFromStack(TitleStackTarget::Both)),
            (23, 1, _) => Ok(Self::RestoreWindowTitleFromStack(
                TitleStackTarget::IconName,
            )),
            (23, 2, _) => Ok(Self::RestoreWindowTitleFromStack(
                TitleStackTarget::WindowTitle,
            )),
            // xterm ctlseqs: `Ps >= 24` resizes to Ps lines (DECSLPP).
            (lines @ 24.., _, _) => Ok(Self::ResizeWindowToLinesAndColumns {
                rows: ResizeExtent::from_param(Some(lines)),
                columns: ResizeExtent::KeepCurrent,
            }),
            _ => Err(WindowManipulationError::UnrecognizedCommand {
                command,
                param_ps2,
                param_ps3,
            }),
        }
    }
}

impl WindowManipulation {
    /// Parse the parameters of `CSI Ps ; Ps ; Ps t`, where `None` is an
    /// omitted or empty parameter.
    ///
    /// xterm reads an omitted parameter as 0 (`zero_if_default`), except the
    /// sizes of `CSI 4 t` and `CSI 8 t`, where it keeps the current size
    /// (`optional_param`); see [`ResizeExtent`].
    ///
    /// # Errors
    ///
    /// [`WindowManipulationError::UnrecognizedCommand`] if the parameters name
    /// no XTWINOPS operation.
    pub fn from_params(params: &[Option<usize>]) -> Result<Self, WindowManipulationError> {
        let param = |index: usize| params.get(index).copied().flatten();
        match param(0).unwrap_or(0) {
            4 => Ok(Self::ResizeWindow {
                height: ResizeExtent::from_param(param(1)),
                width: ResizeExtent::from_param(param(2)),
            }),
            8 => Ok(Self::ResizeWindowToLinesAndColumns {
                rows: ResizeExtent::from_param(param(1)),
                columns: ResizeExtent::from_param(param(2)),
            }),
            command => Self::try_from((command, param(1).unwrap_or(0), param(2).unwrap_or(0))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer_states::osc99_notification::{
        NotificationOccasion, NotificationUrgency, Osc99ActivationFocus, Osc99ActivationReporting,
        Osc99CloseReporting, Osc99Expiry, Osc99Sound,
    };
    use std::num::NonZeroU32;

    #[test]
    fn notification99_variant_round_trips() {
        let data = Notification99Data {
            id: Some("test-id-42".to_owned()),
            title: "Test Title".to_owned(),
            body: Some("Test body text.".to_owned()),
            icon_data: Some(vec![0x89, 0x50, 0x4e, 0x47]),
            icon_names: vec!["dialog-information".to_owned(), "info".to_owned()],
            icon_cache_key: Some("cache-key-1".to_owned()),
            buttons: vec!["OK".to_owned(), "Cancel".to_owned()],
            activation_reporting: Osc99ActivationReporting::Report,
            activation_focus: Osc99ActivationFocus::Focus,
            close_reporting: Osc99CloseReporting::Silent,
            urgency: NotificationUrgency::Normal,
            occasion: NotificationOccasion::Unfocused,
            sound: Osc99Sound::Named("bell".to_owned()),
            app_name: Some("MyApp".to_owned()),
            notification_types: vec!["email".to_owned()],
            expiry: Osc99Expiry::After(NonZeroU32::new(5000).unwrap()),
        };
        let original = WindowManipulation::Notification99(Box::new(data));
        let cloned = original.clone();

        // Pattern-match the clone and assert all fields survived.
        let WindowManipulation::Notification99(ref d) = cloned else {
            panic!("expected Notification99 variant");
        };

        assert_eq!(d.id.as_deref(), Some("test-id-42"));
        assert_eq!(d.title, "Test Title");
        assert_eq!(d.body.as_deref(), Some("Test body text."));
        assert_eq!(
            d.icon_data.as_deref(),
            Some(&[0x89u8, 0x50, 0x4e, 0x47][..])
        );
        assert_eq!(d.icon_names, vec!["dialog-information", "info"]);
        assert_eq!(d.icon_cache_key.as_deref(), Some("cache-key-1"));
        assert_eq!(d.buttons, vec!["OK", "Cancel"]);
        assert_eq!(d.activation_reporting, Osc99ActivationReporting::Report);
        assert_eq!(d.activation_focus, Osc99ActivationFocus::Focus);
        assert_eq!(d.close_reporting, Osc99CloseReporting::Silent);
        assert_eq!(d.urgency, NotificationUrgency::Normal);
        assert_eq!(d.occasion, NotificationOccasion::Unfocused);
        assert_eq!(d.sound, Osc99Sound::Named("bell".to_owned()));
        assert_eq!(d.app_name.as_deref(), Some("MyApp"));
        assert_eq!(d.notification_types, vec!["email"]);
        assert_eq!(d.expiry, Osc99Expiry::After(NonZeroU32::new(5000).unwrap()));

        // Confirm the variant equals the original.
        assert_eq!(original, cloned);
    }

    #[test]
    fn title_stack_ps_selects_the_labels() {
        let cases = [
            (0, TitleStackTarget::Both),
            (1, TitleStackTarget::IconName),
            (2, TitleStackTarget::WindowTitle),
        ];
        for (ps, target) in cases {
            assert_eq!(
                WindowManipulation::try_from((22, ps, 0)),
                Ok(WindowManipulation::SaveWindowTitleToStack(target))
            );
            assert_eq!(
                WindowManipulation::try_from((23, ps, 0)),
                Ok(WindowManipulation::RestoreWindowTitleFromStack(target))
            );
        }
        assert!(WindowManipulation::try_from((22, 3, 0)).is_err());
        assert!(WindowManipulation::try_from((23, 3, 0)).is_err());
    }

    fn exact(value: usize) -> ResizeExtent {
        ResizeExtent::Exact(NonZeroUsize::new(value).unwrap())
    }

    #[test]
    fn ps_24_and_above_is_a_lines_resize_keeping_the_columns() {
        for lines in [24, 25, 36, 48, 72, 144, usize::MAX] {
            assert_eq!(
                WindowManipulation::try_from((lines, 1, 0)),
                Ok(WindowManipulation::ResizeWindowToLinesAndColumns {
                    rows: exact(lines),
                    columns: ResizeExtent::KeepCurrent,
                })
            );
        }
    }

    #[test]
    fn resize_extent_from_param_follows_xterm() {
        assert_eq!(ResizeExtent::from_param(None), ResizeExtent::KeepCurrent);
        assert_eq!(ResizeExtent::from_param(Some(0)), ResizeExtent::Display);
        assert_eq!(ResizeExtent::from_param(Some(7)), exact(7));
    }

    /// xterm `optional_param`: an omitted or empty size keeps the current
    /// size; an explicit 0 is the display's size.
    #[test]
    fn omitted_resize_sizes_keep_the_current_size() {
        let keep = ResizeExtent::KeepCurrent;
        let lines =
            |rows, columns| Ok(WindowManipulation::ResizeWindowToLinesAndColumns { rows, columns });
        let pixels = |height, width| Ok(WindowManipulation::ResizeWindow { height, width });
        // `CSI 8 ; ; 80 t`, `CSI 8 ; 24 t`, `CSI 8 t`, `CSI 8 ; 0 ; 0 t`.
        assert_eq!(
            WindowManipulation::from_params(&[Some(8), None, Some(80)]),
            lines(keep, exact(80))
        );
        assert_eq!(
            WindowManipulation::from_params(&[Some(8), Some(24)]),
            lines(exact(24), keep)
        );
        assert_eq!(
            WindowManipulation::from_params(&[Some(8)]),
            lines(keep, keep)
        );
        assert_eq!(
            WindowManipulation::from_params(&[Some(8), Some(0), Some(0)]),
            lines(ResizeExtent::Display, ResizeExtent::Display)
        );
        // The same for `CSI 4 t`, in pixels.
        assert_eq!(
            WindowManipulation::from_params(&[Some(4), None, Some(800)]),
            pixels(keep, exact(800))
        );
        assert_eq!(
            WindowManipulation::from_params(&[Some(4), Some(600)]),
            pixels(exact(600), keep)
        );
        assert_eq!(
            WindowManipulation::from_params(&[Some(4)]),
            pixels(keep, keep)
        );
        assert_eq!(
            WindowManipulation::from_params(&[Some(4), Some(0), Some(0)]),
            pixels(ResizeExtent::Display, ResizeExtent::Display)
        );
    }

    /// Every other omitted parameter reads as 0 (`zero_if_default`).
    #[test]
    fn other_omitted_parameters_read_as_zero() {
        assert_eq!(
            WindowManipulation::from_params(&[Some(22), None]),
            Ok(WindowManipulation::SaveWindowTitleToStack(
                TitleStackTarget::Both
            ))
        );
        assert!(WindowManipulation::from_params(&[None]).is_err());
    }

    #[test]
    fn title_stack_target_label_membership() {
        assert!(TitleStackTarget::Both.includes_icon_name());
        assert!(TitleStackTarget::Both.includes_window_title());
        assert!(TitleStackTarget::IconName.includes_icon_name());
        assert!(!TitleStackTarget::IconName.includes_window_title());
        assert!(!TitleStackTarget::WindowTitle.includes_icon_name());
        assert!(TitleStackTarget::WindowTitle.includes_window_title());
    }

    #[test]
    fn a_path_exactly_at_the_cap_is_kept_whole() {
        let raw = "p".repeat(MAX_CONSENT_PATH_BYTES);
        assert_eq!(ClaimedText::path(&raw).as_str(), raw);
    }

    #[test]
    fn a_path_one_byte_over_the_cap_is_cut() {
        let raw = "p".repeat(MAX_CONSENT_PATH_BYTES + 1);
        assert_eq!(
            ClaimedText::path(&raw).as_str().len(),
            MAX_CONSENT_PATH_BYTES
        );
    }

    #[test]
    fn a_cut_never_splits_a_character() {
        // Two-byte characters: a cap of an odd number of bytes cannot end
        // inside one.
        let raw = "é".repeat(MAX_CONSENT_NAME_BYTES);
        let name = ClaimedText::name(&raw);
        assert!(name.as_str().len() <= MAX_CONSENT_NAME_BYTES);
        assert!(name.as_str().chars().all(|c| c == 'é'));
    }

    #[test]
    fn a_name_exactly_at_the_cap_is_kept_and_one_over_is_cut() {
        let at = "n".repeat(MAX_CONSENT_NAME_BYTES);
        assert_eq!(ClaimedText::name(&at).as_str(), at);
        let over = "n".repeat(MAX_CONSENT_NAME_BYTES + 1);
        assert_eq!(
            ClaimedText::name(&over).as_str().len(),
            MAX_CONSENT_NAME_BYTES
        );
    }

    #[test]
    fn control_characters_are_removed_from_claimed_text() {
        assert_eq!(
            ClaimedText::name("a\x1b[31mb\nc\u{9b}d").as_str(),
            "a[31mbcd"
        );
    }

    #[test]
    fn paths_exactly_at_the_count_cap_have_no_overflow() {
        let paths: Vec<String> = (0..MAX_CONSENT_PATHS).map(|n| format!("/f{n}")).collect();
        let requested = RequestedPaths::new(&paths);
        assert_eq!(requested.paths().len(), MAX_CONSENT_PATHS);
        assert_eq!(requested.overflow(), 0);
    }

    #[test]
    fn paths_over_the_count_cap_are_counted_not_carried() {
        let paths: Vec<String> = (0..MAX_CONSENT_PATHS + 3)
            .map(|n| format!("/f{n}"))
            .collect();
        let requested = RequestedPaths::new(&paths);
        assert_eq!(requested.paths().len(), MAX_CONSENT_PATHS);
        assert_eq!(requested.overflow(), 3);
        assert_eq!(requested.paths()[0].as_str(), "/f0");
    }

    #[test]
    fn a_send_request_carries_no_paths_and_counts_no_bytes() {
        assert_eq!(ConsentProtocol::file_send().payload_bytes(), 0);
    }

    #[test]
    fn payload_bytes_counts_carried_paths_and_the_name() {
        assert_eq!(
            ConsentProtocol::file_receive(["ab", "cde"]).payload_bytes(),
            5
        );
        let clipboard = ConsentProtocol::clipboard(
            ClipboardOperation::Write,
            ClipboardLocation::Primary,
            Some("abcd"),
        );
        assert_eq!(clipboard.payload_bytes(), 4);
        let unnamed = ConsentProtocol::clipboard(
            ClipboardOperation::Read,
            ClipboardLocation::Clipboard,
            None,
        );
        assert_eq!(unnamed.payload_bytes(), 0);
    }

    #[test]
    fn a_consent_id_round_trips() {
        assert_eq!(ConsentId::new(7).get(), 7);
    }
}
