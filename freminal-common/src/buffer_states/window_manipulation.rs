// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::num::NonZeroUsize;

use thiserror::Error;

use super::consent::{ConsentId, ConsentProtocol, SessionChoice};
use super::kitty_clipboard::{ClipboardBytes, ClipboardLocation, RequestTag};
use super::osc_terminator::OscTerminator;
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
    /// A program reported that it cannot continue until the user acts
    /// (a permission, a question, a sign-in).
    ProgramBlocked,
    /// A program reported that it finished.
    ProgramDone,
    /// A program reported that it failed.
    ProgramError,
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

/// A place an OSC 52 operation reads or writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Osc52Location {
    /// The ordinary copy/paste clipboard.
    Clipboard,
    /// The PRIMARY selection (X11 and Wayland).
    Primary,
}

impl Osc52Location {
    /// The `Pc` character a reply about this location carries: `c` for the
    /// clipboard, `p` for PRIMARY.
    #[must_use]
    pub const fn reply_selection(self) -> &'static str {
        match self {
            Self::Clipboard => "c",
            Self::Primary => "p",
        }
    }
}

/// The decoded data of an OSC 52 write: arbitrary bytes the program chose, and
/// possibly clipboard content the user copied elsewhere.
///
/// A newtype so that no derived `Debug` can print them: formatting one shows
/// only its length, which keeps the bytes out of every log line and panic
/// message that formats a command carrying them.
#[derive(Clone, PartialEq, Eq)]
pub struct Osc52Payload(Vec<u8>);

impl Osc52Payload {
    /// Wrap `bytes`.
    #[must_use]
    pub const fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    /// The bytes.
    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }

    /// The number of bytes.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there are no bytes, which is a write that clears.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for Osc52Payload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Osc52Payload(<{} bytes>)", self.0.len())
    }
}

/// What a finished kitty clipboard write (`OSC 5522`) offers: the bytes of each
/// MIME type, in the order they were sent, and the aliases that point one type
/// name at another's bytes.
///
/// The terminal handler has already decoded the base64 and checked every name
/// (non-empty, printable ASCII, within the length cap), so a name is a plain
/// `String`; the consumer still validates it with its own type before use.
/// The bytes are clipboard content a program chose, so `Debug` shows counts and
/// a byte total only.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct KittyClipboardWriteData {
    entries: Vec<KittyWriteEntry>,
    aliases: Vec<KittyWriteAlias>,
}

/// One MIME type of a kitty clipboard write: its name and its bytes.
pub type KittyWriteEntry = (String, Vec<u8>);

/// One alias of a kitty clipboard write: `(alias, target)`.
pub type KittyWriteAlias = (String, String);

impl KittyClipboardWriteData {
    /// Wrap `entries` (`(mime, bytes)`) and `aliases` (`(alias, target)`).
    #[must_use]
    pub const fn new(entries: Vec<KittyWriteEntry>, aliases: Vec<KittyWriteAlias>) -> Self {
        Self { entries, aliases }
    }

    /// The `(mime, bytes)` pairs, in the order they were sent.
    #[must_use]
    pub fn entries(&self) -> &[KittyWriteEntry] {
        &self.entries
    }

    /// Take the `(mime, bytes)` pairs and the `(alias, target)` pairs, so the
    /// bytes can move on without a copy.
    #[must_use]
    pub fn into_parts(self) -> (Vec<KittyWriteEntry>, Vec<KittyWriteAlias>) {
        (self.entries, self.aliases)
    }

    /// The `(alias, target)` pairs.
    #[must_use]
    pub fn aliases(&self) -> &[KittyWriteAlias] {
        &self.aliases
    }

    /// The bytes of every entry, summed.
    #[must_use]
    pub fn total_bytes(&self) -> usize {
        self.entries
            .iter()
            .fold(0, |sum, (_, bytes)| sum.saturating_add(bytes.len()))
    }
}

impl std::fmt::Debug for KittyClipboardWriteData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "KittyClipboardWriteData(<{} types, {} bytes, {} aliases>)",
            self.entries.len(),
            self.total_bytes(),
            self.aliases.len()
        )
    }
}

/// What a kitty clipboard read (`OSC 5522`, `type=read`) asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KittyClipboardReadRequest {
    /// The MIME types the selection holds (a `.` request).
    List,
    /// The bytes of these MIME types, in the order they were asked for. The
    /// names are decoded as received, so they may not be valid names; the
    /// reader validates each and leaves out the ones it cannot use.
    Types(Vec<ClipboardBytes>),
}

/// The locations the `Pc` parameter of an OSC 52 sequence names, once every
/// character freminal cannot honour has been dropped and duplicates collapsed.
///
/// Each `Pc` character maps on its own, as in kitty: `c` and `s` are the
/// clipboard and `p` is PRIMARY. A secondary selection (`q`), the cut buffers
/// (`0`-`7`) and any other character are dropped, because freminal has none of
/// them. An empty `Pc` is `s0`, which is the clipboard. The order is that of
/// first appearance, which is the order replies to a query are sent in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Osc52Selection {
    /// The clipboard only.
    Clipboard,
    /// PRIMARY only.
    Primary,
    /// Both, the clipboard named first.
    ClipboardThenPrimary,
    /// Both, PRIMARY named first.
    PrimaryThenClipboard,
}

impl Osc52Selection {
    /// The locations `pc` names, or `None` when none of its characters is a
    /// location freminal has (the sequence then does nothing).
    #[must_use]
    pub fn parse(pc: &[u8]) -> Option<Self> {
        if pc.is_empty() {
            return Some(Self::Clipboard);
        }
        let mut first: Option<Osc52Location> = None;
        let mut second: Option<Osc52Location> = None;
        for byte in pc {
            let location = match byte {
                b'c' | b's' => Osc52Location::Clipboard,
                b'p' => Osc52Location::Primary,
                _ => continue,
            };
            match first {
                None => first = Some(location),
                Some(seen) if seen != location && second.is_none() => second = Some(location),
                Some(_) => {}
            }
        }
        match (first, second) {
            (Some(Osc52Location::Clipboard), None) => Some(Self::Clipboard),
            (Some(Osc52Location::Primary), None) => Some(Self::Primary),
            (Some(Osc52Location::Clipboard), Some(_)) => Some(Self::ClipboardThenPrimary),
            (Some(Osc52Location::Primary), Some(_)) => Some(Self::PrimaryThenClipboard),
            (None, _) => None,
        }
    }

    /// The distinct locations, in first-seen order.
    #[must_use]
    pub const fn locations(self) -> &'static [Osc52Location] {
        match self {
            Self::Clipboard => &[Osc52Location::Clipboard],
            Self::Primary => &[Osc52Location::Primary],
            Self::ClipboardThenPrimary => &[Osc52Location::Clipboard, Osc52Location::Primary],
            Self::PrimaryThenClipboard => &[Osc52Location::Primary, Osc52Location::Clipboard],
        }
    }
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
/// - `SetClipboard` writes the decoded bytes to each location it names (the
///   clipboard, PRIMARY or both) through the windowing layer.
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
    /// OSC 52 clipboard set: the locations to write and the decoded bytes,
    /// which are not necessarily text. Empty bytes clear the locations.
    SetClipboard(Osc52Selection, Osc52Payload),
    /// A finished kitty clipboard write (`OSC 5522`): the selection to set and
    /// everything the program offered for it.
    ///
    /// The GUI applies the write under `[security] allow_clipboard_write` and
    /// answers it with a `GuiReply::KittyClipboardWrite` echoing `tag`, so it
    /// travels in the Report class.
    SetClipboardContent {
        /// The request's `id`, echoed in the reply.
        tag: Option<RequestTag>,
        /// The selection to write.
        location: ClipboardLocation,
        /// The data and aliases offered.
        data: KittyClipboardWriteData,
    },
    /// A kitty clipboard read (`OSC 5522`, `type=read`) the program is allowed
    /// to make: the selection to read and what to read from it.
    ///
    /// The GUI performs the read or the listing and answers it with one
    /// `GuiReply::KittyClipboardData` echoing `tag`, so it travels in the
    /// Report class.
    ReadClipboardContent {
        /// The request's `id`, echoed in the reply.
        tag: Option<RequestTag>,
        /// The selection to read.
        location: ClipboardLocation,
        /// A listing, or the types to read.
        request: KittyClipboardReadRequest,
    },
    /// OSC 52 clipboard query that policy permits: the locations asked about.
    /// The GUI reads each and responds, once per location, with
    /// `OSC 52 ; <c or p> ; <base64> <terminator>`, where the terminator is
    /// the one the query ended with, carried here so the GUI hands it back in
    /// the reply.
    QueryClipboard(Osc52Selection, OscTerminator),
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
    /// A program's request to have the terminal read an image from a file or
    /// shared-memory object was refused, and the pane has not yet told the
    /// user so. Raised at most once per pane; the GUI shows a toast. Carries
    /// no path or other program-supplied text.
    KittyFileImagesRefused(ImageRefusalNotice),
}

/// Why the user is told that a pane's image-from-file requests were refused.
///
/// One pane raises one notice for its lifetime, whichever of these it is first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageRefusalNotice {
    /// The `deny` policy stopped the request.
    Blocked,
    /// The user chose Deny at the prompt (the refusal of that request, or of a
    /// later one by the pane's sticky denial).
    UserDenied,
    /// The user did not answer the prompt in time.
    TimedOut,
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

    #[test]
    fn osc52_each_selection_character_maps_on_its_own() {
        assert_eq!(Osc52Selection::parse(b"c"), Some(Osc52Selection::Clipboard));
        assert_eq!(Osc52Selection::parse(b"s"), Some(Osc52Selection::Clipboard));
        assert_eq!(Osc52Selection::parse(b"p"), Some(Osc52Selection::Primary));
    }

    #[test]
    fn osc52_empty_selection_is_the_clipboard() {
        assert_eq!(Osc52Selection::parse(b""), Some(Osc52Selection::Clipboard));
    }

    #[test]
    fn osc52_secondary_cut_buffers_and_unknown_characters_are_dropped() {
        for dropped in [
            &b"q"[..],
            b"0",
            b"1",
            b"2",
            b"3",
            b"4",
            b"5",
            b"6",
            b"7",
            b"x",
            b"8",
        ] {
            assert_eq!(Osc52Selection::parse(dropped), None, "{dropped:?}");
        }
        assert_eq!(
            Osc52Selection::parse(b"0q7"),
            None,
            "no supported location remains"
        );
        assert_eq!(
            Osc52Selection::parse(b"q0p"),
            Some(Osc52Selection::Primary),
            "dropped characters do not hide a supported one"
        );
    }

    #[test]
    fn osc52_locations_are_distinct_and_in_first_seen_order() {
        assert_eq!(
            Osc52Selection::parse(b"cp"),
            Some(Osc52Selection::ClipboardThenPrimary)
        );
        assert_eq!(
            Osc52Selection::parse(b"pc"),
            Some(Osc52Selection::PrimaryThenClipboard)
        );
        assert_eq!(
            Osc52Selection::parse(b"ccsp"),
            Some(Osc52Selection::ClipboardThenPrimary),
            "c and s are one location"
        );
        assert_eq!(Osc52Selection::parse(b"ppp"), Some(Osc52Selection::Primary));
        assert_eq!(
            Osc52Selection::parse(b"pcp").map(Osc52Selection::locations),
            Some(&[Osc52Location::Primary, Osc52Location::Clipboard][..])
        );
    }

    #[test]
    fn osc52_payload_debug_shows_the_length_and_no_byte() {
        let payload = Osc52Payload::new(b"SECRETDATA".to_vec());
        assert_eq!(format!("{payload:?}"), "Osc52Payload(<10 bytes>)");
        let command = WindowManipulation::SetClipboard(Osc52Selection::Primary, payload);
        let shown = format!("{command:?} {command:#?}");
        assert!(
            !shown.contains("SECRET"),
            "the SECRET marker leaked into the Debug output"
        );
        assert!(
            !shown.contains("83"),
            "a decimal byte list leaked into the Debug output"
        );
    }

    #[test]
    fn kitty_clipboard_write_data_debug_shows_counts_and_no_byte_or_name() {
        let data = KittyClipboardWriteData::new(
            vec![
                ("secret/type".to_owned(), b"SECRETDATA".to_vec()),
                ("other/type".to_owned(), vec![1, 2]),
            ],
            vec![("alias/name".to_owned(), "secret/type".to_owned())],
        );
        assert_eq!(data.total_bytes(), 12);
        let command = WindowManipulation::SetClipboardContent {
            tag: RequestTag::sanitise(b"TAGSECRET"),
            location: ClipboardLocation::Clipboard,
            data,
        };
        let shown = format!("{command:?} {command:#?}");
        assert!(
            shown.contains("2 types, 12 bytes, 1 aliases"),
            "the counts summary is missing from the Debug output"
        );
        let leaked = ["SECRET", "secret", "alias/name", "other"]
            .into_iter()
            .any(|marker| shown.contains(marker));
        assert!(!leaked, "a secret marker appeared in the Debug output");
    }

    #[test]
    fn kitty_clipboard_write_data_parts_move_out_unchanged() {
        let data = KittyClipboardWriteData::new(
            vec![("a/b".to_owned(), vec![9])],
            vec![("c/d".to_owned(), "a/b".to_owned())],
        );
        assert_eq!(data.entries(), [("a/b".to_owned(), vec![9])]);
        assert_eq!(data.aliases(), [("c/d".to_owned(), "a/b".to_owned())]);
        let (entries, aliases) = data.into_parts();
        assert_eq!(entries, vec![("a/b".to_owned(), vec![9])]);
        assert_eq!(aliases, vec![("c/d".to_owned(), "a/b".to_owned())]);
    }

    #[test]
    fn osc52_payload_accessors() {
        let payload = Osc52Payload::new(vec![1, 2, 3]);
        assert_eq!(payload.as_slice(), [1, 2, 3]);
        assert_eq!(payload.len(), 3);
        assert!(!payload.is_empty());
        assert!(Osc52Payload::new(Vec::new()).is_empty());
    }

    #[test]
    fn osc52_reply_selection_is_c_or_p() {
        assert_eq!(Osc52Location::Clipboard.reply_selection(), "c");
        assert_eq!(Osc52Location::Primary.reply_selection(), "p");
    }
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
}
