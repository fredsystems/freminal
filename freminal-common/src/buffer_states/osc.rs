// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::convert::Infallible;
use std::path::PathBuf;
use std::str::FromStr;

use crate::buffer_states::{
    file_transfer::FtCommand,
    ftcs::FtcsMarker,
    kitty_clipboard::KittyClipboardParse,
    osc_color::{DynamicColorOp, PaletteColorOp, PaletteReset},
    osc_color_control::ColorControlItem,
    osc_terminator::OscTerminator,
    pointer_shape::PointerShapeOp,
    program_status::ProgramStatusCommand,
    progress::ProgressUpdate,
    text_sizing::{TextSizing, TextSizingText},
    url::{MAX_DECLARED_URL_ID_BYTES, MAX_DETECTED_URL_BYTES, Url},
    window_manipulation::{Osc52Payload, Osc52Selection},
};
use crate::colors::DynamicColorSlot;
use crate::key_value::{KeyValueItem, KeyValueSeparator, tokenize};
use std::fmt;

/// iTerm2 inline image dimension specification.
///
/// Used for `width` and `height` parameters in `OSC 1337 ; File=` sequences.
/// Possible values: `N` (cells), `Npx` (pixels), `N%` (percentage), `auto`.
#[derive(Eq, PartialEq, Debug, Clone)]
pub enum ImageDimension {
    /// Size in terminal cells.
    Cells(u32),
    /// Size in pixels.
    Pixels(u32),
    /// Size as a percentage of the terminal area.
    Percent(u32),
    /// Let the terminal decide automatically.
    Auto,
}

impl fmt::Display for ImageDimension {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cells(n) => write!(f, "{n}"),
            Self::Pixels(n) => write!(f, "{n}px"),
            Self::Percent(n) => write!(f, "{n}%"),
            Self::Auto => write!(f, "auto"),
        }
    }
}

impl ImageDimension {
    /// Parse an iTerm2 dimension spec string.
    ///
    /// Returns `None` if the string is empty or unparsable.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        if s.is_empty() || s.eq_ignore_ascii_case("auto") {
            return Some(Self::Auto);
        }

        s.strip_suffix("px").map_or_else(
            || {
                s.strip_suffix('%').map_or_else(
                    || s.parse::<u32>().ok().map(Self::Cells),
                    |rest| rest.parse::<u32>().ok().map(Self::Percent),
                )
            },
            |rest| rest.parse::<u32>().ok().map(Self::Pixels),
        )
    }
}

/// Parsed data from an iTerm2 `OSC 1337 ; File=` inline image sequence.
#[derive(Eq, PartialEq, Debug, Clone)]
pub struct ITerm2InlineImageData {
    /// Original filename (decoded from base64 name parameter), if provided.
    pub name: Option<String>,
    /// Declared file size in bytes, if provided.
    pub size: Option<usize>,
    /// Requested display width.
    pub width: Option<ImageDimension>,
    /// Requested display height.
    pub height: Option<ImageDimension>,
    /// Whether to preserve the image's aspect ratio (default: true).
    pub preserve_aspect_ratio: bool,
    /// Whether to display inline (true) or treat as download (false).
    pub inline: bool,
    /// When true, the cursor position is preserved after image placement
    /// (iTerm2 `doNotMoveCursor=1`).  Default: false.
    pub do_not_move_cursor: bool,
    /// Raw decoded file bytes (from base64 payload).
    pub data: Vec<u8>,
}

#[derive(Eq, PartialEq, Debug)]
pub enum OscTarget {
    /// OSC 0: the icon name and the window title.
    IconNameAndTitle,
    /// OSC 2: the window title.
    TitleBar,
    /// OSC 1: the icon name.
    IconName,
    // https://iterm2.com/documentation-escape-codes.html
    Ftcs,
    Clipboard,
    PaletteColor,
    ResetPaletteColor,
    RemoteHost,
    Url,
    /// OSC 10-19 — set or query one or more dynamic colours.
    ///
    /// Carries the OSC number the sequence started with (`10..=19`). The first
    /// value applies to that code, each following value to the next code.
    DynamicColors(u16),
    /// OSC 110-119 — reset the dynamic colour for code `n - 100`. Carries the
    /// OSC number (`110..=119`).
    ResetDynamicColor(u16),
    /// OSC 22 — kitty pointer shapes: set, push, pop and query the pointer
    /// (mouse cursor) shape.  Only a query is answered.
    PointerShape,
    /// OSC 66 — kitty text sizing: `OSC 66 ; metadata ; text ST`.
    TextSizing,
    /// OSC 9 — iTerm2/WezTerm desktop notification.  The entire payload after
    /// `9;` is the notification body; there is no separate title.  One-way,
    /// fire-and-forget.
    Notify9,
    /// OSC 777 — urxvt-style desktop notification of the form
    /// `notify;TITLE;BODY`.  One-way, fire-and-forget.
    Notify777,
    /// OSC 99 — kitty stateful desktop notification.
    Notify99,
    Unknown,
    ITerm2,
    /// OSC 1338 — Freminal-private shell-information sub-protocol.
    ///
    /// Emitted by the bundled shell-integration scripts (bash / zsh / fish)
    /// at session start to convey out-of-band metadata that freminal cannot
    /// reliably observe from the parent process environment.  The first
    /// (and currently only) sub-command is `HISTFILE=<path>`, which lets
    /// the command-history palette read the *correct* history file when
    /// `$HISTFILE` was set as a non-exported shell variable in `.zshrc` /
    /// `.bashrc` and therefore invisible to freminal at PTY spawn time.
    ///
    /// OSC 1338 is adjacent to iTerm2's OSC 1337 (signalling private use)
    /// and unassigned in any public registry.  Sub-commands follow
    /// `key=value` semantics with raw (un-encoded) values.
    ShellInfo,
    /// OSC 7501 — the Program Status Protocol: a program reports whether it is
    /// idle, working, blocked on the user, done or failed.
    ProgramStatus,
    /// OSC 5113 — kitty file transfer.
    KittyFileTransfer,
    /// OSC 5522 — kitty clipboard.
    KittyClipboard,
    /// OSC 21 — kitty colour control: set, query and reset named colours and
    /// palette entries in one sequence.
    ColorControl,
    /// OSC 30001 — kitty colour stack: push the current colours.
    PushColors,
    /// OSC 30101 — kitty colour stack: pop and restore the colours.
    PopColors,
}

// A list of command we may need to handle. I'm sure there is more.

// OSC 0	SETTITLE	Change Window & Icon Title
// OSC 1	SETICON	Change Icon Title
// OSC 2	SETWINTITLE	Change Window Title
// OSC 3	SETXPROP	Set X11 property
// OSC 4	SETCOLPAL	Set/Query color palette
// OSC 7	SETCWD	Set current working directory
// OSC 8	HYPERLINK	Hyperlinked Text
// OSC 10	COLORFG	Change or request text foreground color.
// OSC 11	COLORBG	Change or request text background color.
// OSC 12	COLORCURSOR	Change text cursor color to Pt.
// OSC 13	COLORMOUSEFG	Change mouse foreground color.
// OSC 14	COLORMOUSEBG	Change mouse background color.
// OSC 50	SETFONT	Get or set font.
// OSC 52	CLIPBOARD	Clipboard management.
// OSC 60	SETFONTALL	Get or set all font faces, styles, size.
// OSC 104	RCOLPAL	Reset color full palette or entry
// OSC 106	COLORSPECIAL	Enable/disable Special Color Number c.
// OSC 110	RCOLORFG	Reset VT100 text foreground color.
// OSC 111	RCOLORBG	Reset VT100 text background color.
// OSC 112	RCOLORCURSOR	Reset text cursor color.
// OSC 113	RCOLORMOUSEFG	Reset mouse foreground color.
// OSC 114	RCOLORMOUSEBG	Reset mouse background color.
// OSC 117	RCOLORHIGHLIGHTBG	Reset highlight background color.
// OSC 119	RCOLORHIGHLIGHTFG	Reset highlight foreground color.
// OSC 777	NOTIFY	Send Notification.
// OSC 888	DUMPSTATE	Dumps internal state to debug stream.

impl From<&AnsiOscToken> for OscTarget {
    fn from(value: &AnsiOscToken) -> Self {
        match value {
            AnsiOscToken::OscValue(0) => Self::IconNameAndTitle,
            AnsiOscToken::OscValue(2) => Self::TitleBar,
            AnsiOscToken::OscValue(1) => Self::IconName,
            AnsiOscToken::OscValue(4) => Self::PaletteColor,
            AnsiOscToken::OscValue(7) => Self::RemoteHost,
            AnsiOscToken::OscValue(8) => Self::Url,
            AnsiOscToken::OscValue(9) => Self::Notify9,
            AnsiOscToken::OscValue(99) => Self::Notify99,
            AnsiOscToken::OscValue(code @ 10..=19) => Self::DynamicColors(*code),
            AnsiOscToken::OscValue(21) => Self::ColorControl,
            AnsiOscToken::OscValue(22) => Self::PointerShape,
            AnsiOscToken::OscValue(52) => Self::Clipboard,
            AnsiOscToken::OscValue(66) => Self::TextSizing,
            AnsiOscToken::OscValue(104) => Self::ResetPaletteColor,
            AnsiOscToken::OscValue(code @ 110..=119) => Self::ResetDynamicColor(*code),
            AnsiOscToken::OscValue(133) => Self::Ftcs,
            AnsiOscToken::OscValue(1337) => Self::ITerm2,
            AnsiOscToken::OscValue(1338) => Self::ShellInfo,
            AnsiOscToken::OscValue(777) => Self::Notify777,
            AnsiOscToken::OscValue(5113) => Self::KittyFileTransfer,
            AnsiOscToken::OscValue(5522) => Self::KittyClipboard,
            AnsiOscToken::OscValue(7501) => Self::ProgramStatus,
            AnsiOscToken::OscValue(30001) => Self::PushColors,
            AnsiOscToken::OscValue(30101) => Self::PopColors,
            _ => Self::Unknown,
        }
    }
}

#[derive(Eq, PartialEq, Debug, Clone)]
pub enum UrlResponse {
    Url(Url),
    End,
}

impl std::fmt::Display for UrlResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Url(url) => write!(f, "Url({url})"),
            Self::End => write!(f, "End"),
        }
    }
}

/// Maximum number of `key=value` items read from the parameter field of an
/// OSC 8 hyperlink sequence. Items past the cap are ignored.
pub const MAX_OSC8_PARAMS: usize = 64;

impl UrlResponse {
    /// Parse the body of an OSC 8 hyperlink sequence.
    ///
    /// The wire shape is `OSC 8 ; params ; URI ST`. `body` is everything after
    /// the leading `8;`, i.e. `params ; URI` as raw bytes.
    ///
    /// - A body with no `;`, or an empty URI, ends the hyperlink
    ///   (`Some(UrlResponse::End)`).
    /// - The body is split at the **first** `;`, so the URI is the whole
    ///   remainder and may itself contain `;`.
    /// - `params` is a `:`-separated list; only the first `id=` item with a
    ///   non-empty, UTF-8 value is used, as the link id.
    /// - A URI longer than [`MAX_DETECTED_URL_BYTES`] makes no link: it ends
    ///   the current one, so the text after it does not join the link before.
    ///   This is decided first, whatever the bytes are. (A sequence too long for
    ///   the parser never gets here: it is dropped whole, like any other.)
    /// - An id longer than [`MAX_DECLARED_URL_ID_BYTES`] is ignored.
    /// - A URI that is not valid UTF-8 yields `None` (no output).
    #[must_use]
    pub fn from_osc8_body(body: &[u8]) -> Option<Self> {
        let Some(sep) = body.iter().position(|b| *b == b';') else {
            return Some(Self::End);
        };
        let (params, rest) = body.split_at(sep);
        let uri = rest.get(1..).unwrap_or_default();
        if uri.is_empty() {
            return Some(Self::End);
        }
        if uri.len() > MAX_DETECTED_URL_BYTES {
            return Some(Self::End);
        }
        let url = std::str::from_utf8(uri).ok()?.to_owned();

        let id = tokenize(params, KeyValueSeparator::Colon, MAX_OSC8_PARAMS)
            .map_while(Result::ok)
            .find_map(|item| match item {
                KeyValueItem::Pair { key, value } if key == b"id" && !value.is_empty() => {
                    Some(value)
                }
                _ => None,
            })
            .filter(|value| value.len() <= MAX_DECLARED_URL_ID_BYTES)
            .and_then(|value| std::str::from_utf8(value).ok())
            .map(str::to_owned);

        Some(Self::Url(Url::new(id, url)))
    }
}

#[derive(Eq, PartialEq, Debug, Default, Clone)]
pub enum AnsiOscType {
    #[default]
    NoOp,
    Ftcs(FtcsMarker),
    /// OSC 2: set the window title.
    SetTitleBar(String),
    /// OSC 1: set the icon name.
    SetIconName(String),
    /// OSC 0: set the icon name and the window title.
    SetIconNameAndTitle(String),
    Url(UrlResponse),
    RemoteHost(String),
    /// OSC 1337 File= inline image (iTerm2 protocol).
    ITerm2FileInline(ITerm2InlineImageData),
    /// OSC 1337 `MultipartFile`= begin (iTerm2 multipart protocol).
    /// Carries the metadata (name, size, width, height, etc.) with empty data.
    ITerm2MultipartBegin(ITerm2InlineImageData),
    /// OSC 1337 `FilePart`= chunk (iTerm2 multipart protocol).
    /// Carries decoded bytes from one base64-encoded chunk.
    ITerm2FilePart(Vec<u8>),
    /// OSC 1337 `FileEnd` (iTerm2 multipart protocol).
    /// Signals the end of a multipart file transfer.
    ITerm2FileEnd,
    /// OSC 1337 unrecognised sub-command (silently consumed).
    ITerm2Unknown,
    /// OSC 52 clipboard set: the locations named + the decoded bytes, which
    /// are not necessarily text. Empty bytes clear the locations.
    SetClipboard(Osc52Selection, Osc52Payload),
    /// OSC 52 clipboard query: the locations asked about, and the terminator
    /// the query ended with (the reply ends with it too).
    QueryClipboard(Osc52Selection, OscTerminator),
    /// OSC 4 — the set / query operations of one sequence, in wire order, and
    /// the terminator the sequence ended with (a query's reply ends with it).
    PaletteColors(Vec<PaletteColorOp>, OscTerminator),
    /// OSC 104 — reset the whole palette, or the listed entries.
    ResetPaletteColors(PaletteReset),
    /// OSC 10-19 — the set / query operations of one sequence that apply to a
    /// supported dynamic colour slot, in wire order, and the terminator the
    /// sequence ended with (a query's reply ends with it).
    DynamicColors(Vec<DynamicColorOp>, OscTerminator),
    /// OSC 110 / 111 / 112 / 117 / 119 — reset one dynamic colour slot.
    ResetDynamicColor(DynamicColorSlot),
    /// OSC 22 — one kitty pointer-shape operation (set, push, pop or query),
    /// and the terminator the sequence ended with (a query's reply ends with
    /// it).
    PointerShape(PointerShapeOp, OscTerminator),
    /// OSC 1338 `HISTFILE=<path>` — freminal-private shell-information
    /// sub-command reporting the live shell's history-file path.
    ///
    /// Carried in the snapshot so the GUI can replace the env-derived
    /// command-history seed with the authoritative path the shell itself
    /// reports.  See [`OscTarget::ShellInfo`].
    ShellInfoHistFile(PathBuf),
    /// OSC 9 / OSC 777 — desktop notification request.
    ///
    /// `source` records which OSC sequence produced this notification, so
    /// the GUI can honour the per-source `notifications.osc_9` /
    /// `notifications.osc_777` enable toggles.  `title` is `None` for OSC 9
    /// (which has no title field) and `Some` for OSC 777
    /// (`notify;TITLE;BODY`) when a title is present.  `body` holds the
    /// notification text.  One-way; the GUI routes it to a toast and/or the
    /// system notification daemon per the `[notifications]` config.
    Notify {
        /// Which OSC sequence produced this notification.
        source: OscNotifySource,
        /// The notification title, if any.
        title: Option<String>,
        /// The notification body text.
        body: String,
    },
    /// OSC 99 — kitty stateful desktop notification, carrying the
    /// fully-parsed [`crate::buffer_states::osc_notify_99::Osc99Command`].
    /// Chunk reassembly / transport / GUI are handled downstream.
    ///
    /// The terminator the chunk ended with is carried because a `p=?` query's
    /// reply ends with it.
    Notify99(
        crate::buffer_states::osc_notify_99::Osc99Command,
        OscTerminator,
    ),
    /// OSC 99 chunk the parser refused (an oversized sequence or too many
    /// metadata items).  Carries only the best-effort `i=` and `d=` it held,
    /// so the handler can abandon the transfer the chunk belonged to instead
    /// of assembling the rest of it into a truncated notification.  Subject to
    /// the same support gate as [`AnsiOscType::Notify99`].
    Notify99Rejected(crate::buffer_states::osc_notify_99::Osc99RejectedChunk),
    /// OSC 9;4 — ConEmu-style progress-state update.
    ///
    /// Parsed from `OSC 9 ; 4 ; s [ ; v ] ST` by the OSC 9 handler. Carries
    /// the wire-form [`ProgressUpdate`], which the terminal handler resolves
    /// against the pane's current `ProgressReport` (the "unchanged when
    /// omitted" rows of the spec table require the previous value, which
    /// only the handler — not this stateless parser type — holds).
    Progress(ProgressUpdate),
    /// OSC 9;9 — `ConEmu` working-directory report.
    ///
    /// Carries the raw path text exactly as the application sent it (the
    /// terminal handler validates it before trusting it, as it does for OSC 7).
    ConEmuWorkingDirectory(String),
    /// OSC 7501 — a validated Program Status Protocol report or query. A
    /// sequence the parser rejects produces nothing. The terminator the
    /// sequence ended with is carried because a query's reply ends with it.
    ProgramStatus(ProgramStatusCommand, OscTerminator),
    /// An `OSC 133 ; A` was seen, from any emitter, tagged or not.
    ///
    /// Untrusted and carrying nothing: the shell-integration gate still drops
    /// an untagged marker for every other purpose. Only the program-status
    /// records consume it, and the one thing it can do there is remove
    /// `working` and `blocked` records, so it needs no trust.
    PromptStartSeen,
    /// OSC 66 — a validated kitty text sizing sequence: its metadata and its
    /// text. A sequence the parser rejects produces nothing. The text is
    /// stream content, and [`TextSizingText`]'s `Debug` prints only its length.
    TextSizing(TextSizing, TextSizingText),
    /// OSC 5113 — a kitty file-transfer command, parsed and validated.
    KittyFileTransfer(Box<FtCommand>),
    /// An OSC 5113 packet within its cap that is not a command: no recognised
    /// action, more keys than allowed, or no keys at all. Carries nothing.
    KittyFileTransferMalformed,
    /// OSC 5522 — one kitty clipboard packet, parsed.
    KittyClipboard(KittyClipboardParse),
    /// An OSC 5113 packet went over its cap and was dropped. Carries nothing:
    /// it tells the protocol that a packet was lost, so a transfer is not
    /// completed from the packets that remain.
    KittyFileTransferOversize,
    /// An OSC 5522 packet went over its cap and was dropped. Carries nothing:
    /// it tells the protocol that a packet was lost, so a write is not
    /// completed from the packets that remain.
    KittyClipboardOversize,
    /// An OSC 5113 packet was cut by CAN or SUB and dropped. Carries nothing,
    /// for the same reason as [`AnsiOscType::KittyFileTransferOversize`].
    KittyFileTransferCancelled,
    /// An OSC 5522 packet was cut by CAN or SUB and dropped. Carries nothing,
    /// for the same reason as [`AnsiOscType::KittyClipboardOversize`].
    KittyClipboardCancelled,
    /// OSC 21 — the items of one kitty colour-control sequence, in wire order.
    /// See <https://sw.kovidgoyal.net/kitty/color-stack/>. The terminator the
    /// sequence ended with is carried because a query's reply ends with it.
    ColorControl(Vec<ColorControlItem>, OscTerminator),
    /// OSC 30001 — push the current colours onto the kitty colour stack. See
    /// <https://sw.kovidgoyal.net/kitty/color-stack/>.
    PushColors,
    /// OSC 30101 — pop the kitty colour stack and restore the colours. See
    /// <https://sw.kovidgoyal.net/kitty/color-stack/>.
    PopColors,
}

/// Which OSC sequence produced a one-way text notification, so the GUI can
/// honour the per-source `notifications.osc_9` / `notifications.osc_777`
/// enable toggles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OscNotifySource {
    /// OSC 9 (`iTerm2` / `WezTerm` simple-body).
    Osc9,
    /// OSC 777 (urxvt `notify;TITLE;BODY`).
    Osc777,
}

impl std::fmt::Display for AnsiOscType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoOp => write!(f, "NoOp"),
            Self::Url(url) => write!(f, "Url({url})"),
            Self::SetTitleBar(value) => write!(f, "SetTitleBar({value:?})"),
            Self::SetIconName(value) => write!(f, "SetIconName({value:?})"),
            Self::SetIconNameAndTitle(value) => write!(f, "SetIconNameAndTitle({value:?})"),
            Self::Ftcs(marker) => write!(f, "Ftcs ({marker})"),
            Self::RemoteHost(value) => write!(f, "RemoteHost ({value:?})"),
            Self::ITerm2FileInline(data) => {
                write!(
                    f,
                    "ITerm2FileInline(name={:?}, size={:?}, {}B payload)",
                    data.name,
                    data.size,
                    data.data.len()
                )
            }
            Self::ITerm2MultipartBegin(data) => {
                write!(
                    f,
                    "ITerm2MultipartBegin(name={:?}, size={:?})",
                    data.name, data.size
                )
            }
            Self::ITerm2FilePart(bytes) => {
                write!(f, "ITerm2FilePart({}B)", bytes.len())
            }
            Self::ITerm2FileEnd => write!(f, "ITerm2FileEnd"),
            Self::ITerm2Unknown => write!(f, "ITerm2Unknown"),
            Self::SetClipboard(sel, content) => {
                write!(f, "SetClipboard({sel:?}, {}B)", content.len())
            }
            Self::QueryClipboard(sel, _) => write!(f, "QueryClipboard({sel:?})"),
            Self::PaletteColors(ops, _) => write!(f, "PaletteColors({ops:?})"),
            Self::ResetPaletteColors(reset) => write!(f, "ResetPaletteColors({reset:?})"),
            Self::DynamicColors(ops, _) => write!(f, "DynamicColors({ops:?})"),
            Self::ResetDynamicColor(slot) => write!(f, "ResetDynamicColor({slot:?})"),
            Self::PointerShape(op, _) => write!(f, "PointerShape({op:?})"),
            Self::ShellInfoHistFile(path) => write!(f, "ShellInfoHistFile({})", path.display()),
            Self::Notify {
                source,
                title,
                body,
            } => write!(
                f,
                "Notify(source={source:?}, title={title:?}, body={body:?})"
            ),
            Self::Notify99(cmd, _) => write!(f, "Notify99(id={:?})", cmd.id),
            Self::Notify99Rejected(rejected) => write!(
                f,
                "Notify99Rejected(id={:?}, chunk_state={:?})",
                rejected.id, rejected.chunk_state
            ),
            Self::Progress(update) => write!(f, "Progress({update:?})"),
            Self::ConEmuWorkingDirectory(path) => write!(f, "ConEmuWorkingDirectory({path:?})"),
            Self::ProgramStatus(command, _) => write!(f, "ProgramStatus({command})"),
            Self::PromptStartSeen => write!(f, "PromptStartSeen"),
            Self::TextSizing(sizing, text) => write!(f, "TextSizing({sizing:?}, {}B)", text.len()),
            Self::KittyFileTransfer(command) => {
                write!(f, "KittyFileTransfer({:?})", command.action)
            }
            Self::KittyFileTransferMalformed => write!(f, "KittyFileTransferMalformed"),
            // The parse result's `Debug` shows lengths only.
            Self::KittyClipboard(parse) => write!(f, "KittyClipboard({parse:?})"),
            Self::KittyFileTransferOversize => write!(f, "KittyFileTransferOversize"),
            Self::KittyClipboardOversize => write!(f, "KittyClipboardOversize"),
            Self::KittyFileTransferCancelled => write!(f, "KittyFileTransferCancelled"),
            Self::KittyClipboardCancelled => write!(f, "KittyClipboardCancelled"),
            // Unknown keys hold raw stream bytes, so only the item count shows.
            Self::ColorControl(items, _) => write!(f, "ColorControl({} items)", items.len()),
            Self::PushColors => write!(f, "PushColors"),
            Self::PopColors => write!(f, "PopColors"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnsiOscToken {
    OscValue(u16),
    String(String),
}

impl FromStr for AnsiOscToken {
    type Err = Infallible;

    fn from_str(s: &str) -> Result<Self, Infallible> {
        s.parse::<u16>().map_or_else(
            |_| Ok(Self::String(s.to_string())),
            |value| Ok(Self::OscValue(value)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer_states::osc_color::ColorRequest;

    // ------------------------------------------------------------------
    // ImageDimension::parse tests
    // ------------------------------------------------------------------

    #[test]
    fn parse_auto_lowercase() {
        assert_eq!(ImageDimension::parse("auto"), Some(ImageDimension::Auto));
    }

    #[test]
    fn parse_auto_mixed_case() {
        assert_eq!(ImageDimension::parse("Auto"), Some(ImageDimension::Auto));
        assert_eq!(ImageDimension::parse("AUTO"), Some(ImageDimension::Auto));
    }

    #[test]
    fn parse_empty_string_is_auto() {
        assert_eq!(ImageDimension::parse(""), Some(ImageDimension::Auto));
    }

    #[test]
    fn parse_whitespace_only_is_auto() {
        assert_eq!(ImageDimension::parse("   "), Some(ImageDimension::Auto));
    }

    #[test]
    fn parse_cells() {
        assert_eq!(ImageDimension::parse("10"), Some(ImageDimension::Cells(10)));
        assert_eq!(ImageDimension::parse("1"), Some(ImageDimension::Cells(1)));
        assert_eq!(ImageDimension::parse("0"), Some(ImageDimension::Cells(0)));
        assert_eq!(
            ImageDimension::parse("200"),
            Some(ImageDimension::Cells(200))
        );
    }

    #[test]
    fn parse_pixels() {
        assert_eq!(
            ImageDimension::parse("100px"),
            Some(ImageDimension::Pixels(100))
        );
        assert_eq!(
            ImageDimension::parse("0px"),
            Some(ImageDimension::Pixels(0))
        );
        assert_eq!(
            ImageDimension::parse("1920px"),
            Some(ImageDimension::Pixels(1920))
        );
    }

    #[test]
    fn parse_percent() {
        assert_eq!(
            ImageDimension::parse("50%"),
            Some(ImageDimension::Percent(50))
        );
        assert_eq!(
            ImageDimension::parse("100%"),
            Some(ImageDimension::Percent(100))
        );
        assert_eq!(
            ImageDimension::parse("0%"),
            Some(ImageDimension::Percent(0))
        );
    }

    #[test]
    fn parse_with_whitespace_padding() {
        assert_eq!(
            ImageDimension::parse("  10px  "),
            Some(ImageDimension::Pixels(10))
        );
        assert_eq!(
            ImageDimension::parse(" 50% "),
            Some(ImageDimension::Percent(50))
        );
        assert_eq!(
            ImageDimension::parse("  5  "),
            Some(ImageDimension::Cells(5))
        );
    }

    #[test]
    fn parse_invalid_returns_none() {
        assert_eq!(ImageDimension::parse("abc"), None);
        assert_eq!(ImageDimension::parse("pxpx"), None);
        assert_eq!(ImageDimension::parse("10em"), None);
        assert_eq!(ImageDimension::parse("-5"), None);
    }

    #[test]
    fn parse_invalid_numeric_suffix_returns_none() {
        // "abcpx" — the "abc" prefix is not a valid number
        assert_eq!(ImageDimension::parse("abcpx"), None);
        // "abc%" — the "abc" prefix is not a valid number
        assert_eq!(ImageDimension::parse("abc%"), None);
    }

    // ------------------------------------------------------------------
    // ImageDimension Display tests
    // ------------------------------------------------------------------

    #[test]
    fn display_cells() {
        assert_eq!(ImageDimension::Cells(10).to_string(), "10");
    }

    #[test]
    fn display_pixels() {
        assert_eq!(ImageDimension::Pixels(100).to_string(), "100px");
    }

    #[test]
    fn display_percent() {
        assert_eq!(ImageDimension::Percent(50).to_string(), "50%");
    }

    #[test]
    fn display_auto() {
        assert_eq!(ImageDimension::Auto.to_string(), "auto");
    }

    // ------------------------------------------------------------------
    // UrlResponse Display tests
    // ------------------------------------------------------------------

    #[test]
    fn display_url_response_end() {
        assert_eq!(UrlResponse::End.to_string(), "End");
    }

    #[test]
    fn display_url_response_url_with_id() {
        use crate::buffer_states::url::Url;
        let r = UrlResponse::Url(Url::new(
            Some("myid".to_string()),
            "https://example.com".to_string(),
        ));
        let s = r.to_string();
        assert!(s.contains("Url"), "got: {s}");
        assert!(s.contains("myid"), "got: {s}");
    }

    #[test]
    fn display_url_response_url_no_id() {
        use crate::buffer_states::url::Url;
        let r = UrlResponse::Url(Url::new(None, "https://example.com".to_string()));
        let s = r.to_string();
        assert!(s.contains("Url"), "got: {s}");
    }

    // ------------------------------------------------------------------
    // UrlResponse::from_osc8_body tests
    // ------------------------------------------------------------------

    fn url_of(id: Option<&str>, url: &str) -> UrlResponse {
        UrlResponse::Url(Url::new(id.map(str::to_owned), url.to_owned()))
    }

    #[test]
    fn osc8_body_url_keeps_semicolons() {
        assert_eq!(
            UrlResponse::from_osc8_body(b";http://a;b"),
            Some(url_of(None, "http://a;b"))
        );
    }

    #[test]
    fn osc8_body_with_id() {
        assert_eq!(
            UrlResponse::from_osc8_body(b"id=x;u"),
            Some(url_of(Some("x"), "u"))
        );
    }

    #[test]
    fn osc8_body_id_among_other_params() {
        assert_eq!(
            UrlResponse::from_osc8_body(b"foo=1:id=x;u"),
            Some(url_of(Some("x"), "u"))
        );
    }

    #[test]
    fn osc8_body_first_id_wins() {
        assert_eq!(
            UrlResponse::from_osc8_body(b"id=a:id=b;u"),
            Some(url_of(Some("a"), "u"))
        );
    }

    #[test]
    fn osc8_body_empty_id_value_is_no_id() {
        assert_eq!(
            UrlResponse::from_osc8_body(b"id=;u"),
            Some(url_of(None, "u"))
        );
    }

    #[test]
    fn osc8_body_uri_over_the_limit_ends_the_link() {
        let longest = "u".repeat(MAX_DETECTED_URL_BYTES);
        assert_eq!(
            UrlResponse::from_osc8_body(format!(";{longest}").as_bytes()),
            Some(url_of(None, &longest))
        );
        assert_eq!(
            UrlResponse::from_osc8_body(format!(";{longest}u").as_bytes()),
            Some(UrlResponse::End)
        );
    }

    #[test]
    fn osc8_body_id_over_the_limit_is_no_id() {
        let longest = "i".repeat(MAX_DECLARED_URL_ID_BYTES);
        assert_eq!(
            UrlResponse::from_osc8_body(format!("id={longest};u").as_bytes()),
            Some(url_of(Some(&longest), "u"))
        );
        assert_eq!(
            UrlResponse::from_osc8_body(format!("id={longest}i;u").as_bytes()),
            Some(url_of(None, "u"))
        );
    }

    #[test]
    fn osc8_body_bare_param_is_no_id() {
        assert_eq!(
            UrlResponse::from_osc8_body(b"foo;u"),
            Some(url_of(None, "u"))
        );
    }

    #[test]
    fn osc8_body_numeric_uri_is_text() {
        assert_eq!(
            UrlResponse::from_osc8_body(b";123"),
            Some(url_of(None, "123"))
        );
    }

    #[test]
    fn osc8_body_empty_uri_is_end() {
        assert_eq!(UrlResponse::from_osc8_body(b";"), Some(UrlResponse::End));
        assert_eq!(
            UrlResponse::from_osc8_body(b"id=x;"),
            Some(UrlResponse::End)
        );
    }

    #[test]
    fn osc8_body_without_separator_is_end() {
        assert_eq!(UrlResponse::from_osc8_body(b""), Some(UrlResponse::End));
        assert_eq!(UrlResponse::from_osc8_body(b"id=x"), Some(UrlResponse::End));
    }

    #[test]
    fn osc8_body_non_utf8_uri_is_none() {
        assert_eq!(UrlResponse::from_osc8_body(b";http://e\xe9"), None);
        assert_eq!(UrlResponse::from_osc8_body(b"id=x;\xff"), None);
    }

    #[test]
    fn osc8_body_non_utf8_id_is_no_id() {
        assert_eq!(
            UrlResponse::from_osc8_body(b"id=\xe9;u"),
            Some(url_of(None, "u"))
        );
    }

    #[test]
    fn osc8_body_non_utf8_params_do_not_block_uri() {
        assert_eq!(
            UrlResponse::from_osc8_body(b"\xe9=1:id=x;u"),
            Some(url_of(Some("x"), "u"))
        );
    }

    #[test]
    fn osc8_body_params_past_cap_are_ignored() {
        let mut body = Vec::new();
        for i in 0..MAX_OSC8_PARAMS {
            body.extend_from_slice(format!("k{i}=v:").as_bytes());
        }
        body.extend_from_slice(b"id=late;u");
        assert_eq!(UrlResponse::from_osc8_body(&body), Some(url_of(None, "u")));
    }

    #[test]
    fn osc8_body_id_at_cap_is_honoured() {
        let mut body = Vec::new();
        for i in 0..MAX_OSC8_PARAMS - 1 {
            body.extend_from_slice(format!("k{i}=v:").as_bytes());
        }
        body.extend_from_slice(b"id=last;u");
        assert_eq!(
            UrlResponse::from_osc8_body(&body),
            Some(url_of(Some("last"), "u"))
        );
    }

    // ------------------------------------------------------------------
    // AnsiOscType Display tests
    // ------------------------------------------------------------------

    #[test]
    fn display_ansi_osc_type_noop() {
        assert_eq!(AnsiOscType::NoOp.to_string(), "NoOp");
    }

    #[test]
    fn display_ansi_osc_pointer_shape() {
        use crate::buffer_states::pointer_shape::{PointerShape, PointerShapeEntry};

        let s = AnsiOscType::PointerShape(
            PointerShapeOp::Set(vec![PointerShapeEntry::Shape(PointerShape::Text)]),
            OscTerminator::St,
        )
        .to_string();
        assert!(s.contains("PointerShape"), "got: {s}");
        assert!(s.contains("Set"), "got: {s}");
        assert!(s.contains("Text"), "got: {s}");
        assert_eq!(
            AnsiOscType::PointerShape(PointerShapeOp::Pop, OscTerminator::St).to_string(),
            "PointerShape(Pop)"
        );
    }

    #[test]
    fn display_ansi_osc_set_clipboard() {
        let s = AnsiOscType::SetClipboard(
            Osc52Selection::Clipboard,
            Osc52Payload::new(b"hello".to_vec()),
        )
        .to_string();
        assert!(s.contains("SetClipboard"), "got: {s}");
        assert!(!s.contains("hello"), "the content is not printed: {s}");

        let osc = AnsiOscType::SetClipboard(
            Osc52Selection::Clipboard,
            Osc52Payload::new(b"SECRETDATA".to_vec()),
        );
        let output =
            crate::buffer_states::terminal_output::TerminalOutput::OscResponse(osc.clone());
        for shown in [
            format!("{osc:?}"),
            format!("{osc:#?}"),
            format!("{output:?}"),
            format!("{output:#?}"),
        ] {
            assert!(!shown.contains("SECRET"), "{shown}");
            assert!(shown.contains("10 bytes"), "{shown}");
        }
    }

    #[test]
    fn display_ansi_osc_query_clipboard() {
        let s =
            AnsiOscType::QueryClipboard(Osc52Selection::Clipboard, OscTerminator::St).to_string();
        assert!(s.contains("QueryClipboard"), "got: {s}");
    }

    #[test]
    fn display_ansi_osc_iterm2_file_end() {
        assert_eq!(AnsiOscType::ITerm2FileEnd.to_string(), "ITerm2FileEnd");
    }

    #[test]
    fn display_ansi_osc_iterm2_unknown() {
        assert_eq!(AnsiOscType::ITerm2Unknown.to_string(), "ITerm2Unknown");
    }

    #[test]
    fn display_ansi_osc_shell_info_histfile() {
        let s =
            AnsiOscType::ShellInfoHistFile(PathBuf::from("/home/user/.zsh_history")).to_string();
        assert!(s.contains("ShellInfoHistFile"), "got: {s}");
        assert!(s.contains("/home/user/.zsh_history"), "got: {s}");
    }

    // ------------------------------------------------------------------
    // AnsiOscType Display: remaining uncovered variants
    // ------------------------------------------------------------------

    #[test]
    fn display_ansi_osc_ftcs() {
        use crate::buffer_states::ftcs::{FtcsMarker, MarkerKey, PromptKind};
        let s = AnsiOscType::Ftcs(FtcsMarker::PromptStart {
            key: MarkerKey::freminal("test"),
            kind: PromptKind::Initial,
            click: None,
        })
        .to_string();
        assert!(s.contains("Ftcs"), "got: {s}");
    }

    #[test]
    fn display_ansi_osc_set_title_bar() {
        let s = AnsiOscType::SetTitleBar("my title".to_string()).to_string();
        assert!(s.contains("SetTitleBar"), "got: {s}");
        assert!(s.contains("my title"), "got: {s}");
    }

    #[test]
    fn display_ansi_osc_url() {
        use crate::buffer_states::url::Url;
        let s = AnsiOscType::Url(UrlResponse::Url(Url::new(
            None,
            "https://example.com".to_string(),
        )))
        .to_string();
        assert!(s.contains("Url"), "got: {s}");
    }

    #[test]
    fn display_ansi_osc_remote_host() {
        let s = AnsiOscType::RemoteHost("user@host".to_string()).to_string();
        assert!(s.contains("RemoteHost"), "got: {s}");
    }

    #[test]
    fn display_ansi_osc_conemu_working_directory() {
        let s = AnsiOscType::ConEmuWorkingDirectory("/home/user".to_string()).to_string();
        assert!(s.contains("ConEmuWorkingDirectory"), "got: {s}");
        assert!(s.contains("/home/user"), "got: {s}");
    }

    #[test]
    fn display_ansi_osc_iterm2_file_inline() {
        let data = ITerm2InlineImageData {
            name: Some("test.png".to_string()),
            size: Some(1024),
            width: None,
            height: None,
            preserve_aspect_ratio: true,
            inline: true,
            do_not_move_cursor: false,
            data: vec![1, 2, 3],
        };
        let s = AnsiOscType::ITerm2FileInline(data).to_string();
        assert!(s.contains("ITerm2FileInline"), "got: {s}");
        assert!(s.contains("test.png"), "got: {s}");
    }

    #[test]
    fn display_ansi_osc_iterm2_multipart_begin() {
        let data = ITerm2InlineImageData {
            name: Some("big.png".to_string()),
            size: Some(4096),
            width: None,
            height: None,
            preserve_aspect_ratio: true,
            inline: true,
            do_not_move_cursor: false,
            data: vec![],
        };
        let s = AnsiOscType::ITerm2MultipartBegin(data).to_string();
        assert!(s.contains("ITerm2MultipartBegin"), "got: {s}");
        assert!(s.contains("big.png"), "got: {s}");
    }

    #[test]
    fn display_ansi_osc_iterm2_file_part() {
        let s = AnsiOscType::ITerm2FilePart(vec![0u8; 16]).to_string();
        assert!(s.contains("ITerm2FilePart"), "got: {s}");
        assert!(s.contains("16"), "got: {s}");
    }

    // ------------------------------------------------------------------
    // OscTarget::from(&AnsiOscToken) — cover the From impl arms
    // ------------------------------------------------------------------

    #[test]
    fn osc_target_from_token_title_bar() {
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(0)),
            OscTarget::IconNameAndTitle
        );
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(2)),
            OscTarget::TitleBar
        );
    }

    #[test]
    fn osc_target_from_token_icon_name() {
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(1)),
            OscTarget::IconName
        );
    }

    #[test]
    fn osc_target_from_token_palette_color() {
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(4)),
            OscTarget::PaletteColor
        );
    }

    #[test]
    fn osc_target_from_token_remote_host() {
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(7)),
            OscTarget::RemoteHost
        );
    }

    #[test]
    fn osc_target_from_token_url() {
        assert_eq!(OscTarget::from(&AnsiOscToken::OscValue(8)), OscTarget::Url);
    }

    #[test]
    fn display_ansi_osc_palette_colors() {
        let s = AnsiOscType::PaletteColors(
            vec![PaletteColorOp {
                index: 7,
                request: ColorRequest::Set((255, 128, 0)),
            }],
            OscTerminator::St,
        )
        .to_string();
        assert!(s.contains("PaletteColors"), "got: {s}");
        assert!(s.contains("255"), "got: {s}");
    }

    #[test]
    fn display_ansi_osc_reset_palette_colors() {
        let all = AnsiOscType::ResetPaletteColors(PaletteReset::All).to_string();
        assert!(all.contains("ResetPaletteColors"), "got: {all}");
        let some = AnsiOscType::ResetPaletteColors(PaletteReset::Indices(vec![3])).to_string();
        assert!(some.contains("Indices"), "got: {some}");
    }

    #[test]
    fn display_ansi_osc_dynamic_colors() {
        let s = AnsiOscType::DynamicColors(
            vec![DynamicColorOp {
                slot: DynamicColorSlot::Background,
                request: ColorRequest::Query,
            }],
            OscTerminator::St,
        )
        .to_string();
        assert!(s.contains("DynamicColors"), "got: {s}");
        assert!(s.contains("Background"), "got: {s}");
    }

    #[test]
    fn display_ansi_osc_reset_dynamic_color() {
        let s = AnsiOscType::ResetDynamicColor(DynamicColorSlot::Cursor).to_string();
        assert!(s.contains("ResetDynamicColor"), "got: {s}");
        assert!(s.contains("Cursor"), "got: {s}");
    }

    #[test]
    fn osc_target_from_token_dynamic_colors_covers_10_to_19() {
        for code in 10..=19u16 {
            assert_eq!(
                OscTarget::from(&AnsiOscToken::OscValue(code)),
                OscTarget::DynamicColors(code),
                "OSC {code}"
            );
        }
    }

    #[test]
    fn osc_target_from_token_reset_dynamic_color_covers_110_to_119() {
        for code in 110..=119u16 {
            assert_eq!(
                OscTarget::from(&AnsiOscToken::OscValue(code)),
                OscTarget::ResetDynamicColor(code),
                "OSC {code}"
            );
        }
    }

    #[test]
    fn osc_target_from_token_neighbours_of_the_colour_ranges_are_unchanged() {
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(9)),
            OscTarget::Notify9
        );
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(20)),
            OscTarget::Unknown
        );
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(109)),
            OscTarget::Unknown
        );
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(120)),
            OscTarget::Unknown
        );
    }

    #[test]
    fn osc_target_from_token_pointer_shape() {
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(22)),
            OscTarget::PointerShape
        );
    }

    #[test]
    fn osc_target_from_token_clipboard() {
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(52)),
            OscTarget::Clipboard
        );
    }

    #[test]
    fn osc_target_from_token_text_sizing() {
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(66)),
            OscTarget::TextSizing
        );
    }

    #[test]
    fn osc_target_from_token_reset_palette() {
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(104)),
            OscTarget::ResetPaletteColor
        );
    }

    #[test]
    fn osc_target_from_token_ftcs() {
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(133)),
            OscTarget::Ftcs
        );
    }

    #[test]
    fn osc_target_from_token_iterm2() {
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(1337)),
            OscTarget::ITerm2
        );
    }

    #[test]
    fn osc_target_from_token_shell_info() {
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(1338)),
            OscTarget::ShellInfo
        );
    }

    #[test]
    fn osc_target_from_token_notify9() {
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(9)),
            OscTarget::Notify9
        );
    }

    #[test]
    fn osc_target_from_token_notify777() {
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(777)),
            OscTarget::Notify777
        );
    }

    #[test]
    fn osc_target_from_token_notify99() {
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(99)),
            OscTarget::Notify99
        );
    }

    #[test]
    fn display_ansi_osc_notify99() {
        use crate::buffer_states::osc_notify_99::{
            Osc99ChunkState, Osc99Command, Osc99PayloadEncoding, Osc99PayloadType,
        };
        let cmd = Osc99Command {
            id: Some("abc".to_owned()),
            payload_type: Osc99PayloadType::Title,
            chunk_state: Osc99ChunkState::Done,
            payload: b"Hello".to_vec(),
            payload_encoding: Osc99PayloadEncoding::Plain,
            action_edits: Vec::new(),
            close_reporting: None,
            app_name: None,
            icon_cache_key: None,
            icon_names: Vec::new(),
            occasion: None,
            sound: None,
            notification_types: Vec::new(),
            urgency: None,
            expiry: None,
        };
        let s = AnsiOscType::Notify99(cmd, OscTerminator::St).to_string();
        assert!(s.contains("Notify99"), "got: {s}");
        assert!(s.contains("abc"), "got: {s}");
    }

    #[test]
    fn display_ansi_osc_notify99_rejected_names_the_transfer() {
        use crate::buffer_states::osc_notify_99::{Osc99ChunkState, Osc99RejectedChunk};
        let s = AnsiOscType::Notify99Rejected(Osc99RejectedChunk {
            id: Some("abc".to_owned()),
            chunk_state: Osc99ChunkState::More,
        })
        .to_string();
        assert!(s.contains("Notify99Rejected"), "got: {s}");
        assert!(s.contains("abc"), "got: {s}");
        assert!(s.contains("More"), "got: {s}");
    }

    #[test]
    fn display_ansi_osc_notify_with_title() {
        let s = AnsiOscType::Notify {
            source: OscNotifySource::Osc777,
            title: Some("Build".to_string()),
            body: "done".to_string(),
        }
        .to_string();
        assert!(s.contains("Notify"), "got: {s}");
        assert!(s.contains("Build"), "got: {s}");
        assert!(s.contains("done"), "got: {s}");
    }

    #[test]
    fn display_ansi_osc_notify_without_title() {
        let s = AnsiOscType::Notify {
            source: OscNotifySource::Osc9,
            title: None,
            body: "hello".to_string(),
        }
        .to_string();
        assert!(s.contains("Notify"), "got: {s}");
        assert!(s.contains("hello"), "got: {s}");
    }

    #[test]
    fn display_ansi_osc_progress() {
        use crate::buffer_states::progress::ProgressUpdate;
        let s = AnsiOscType::Progress(ProgressUpdate::InProgress(42)).to_string();
        assert!(s.contains("Progress"), "got: {s}");
        assert!(s.contains("42"), "got: {s}");
    }

    #[test]
    fn osc_target_from_token_program_status() {
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(7501)),
            OscTarget::ProgramStatus
        );
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(7500)),
            OscTarget::Unknown
        );
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(7502)),
            OscTarget::Unknown
        );
    }

    #[test]
    fn display_ansi_osc_program_status_omits_free_text() {
        use crate::buffer_states::program_status::{
            ProgramStatusCommand, ProgramStatusReport, ReportedState,
        };
        let s = AnsiOscType::ProgramStatus(
            ProgramStatusCommand::Report(ProgramStatusReport::Set {
                id: None,
                state: ReportedState::Idle,
                app: None,
                title: None,
                msg: Some("hidden words".to_owned()),
            }),
            OscTerminator::St,
        )
        .to_string();
        assert!(s.starts_with("ProgramStatus(Set("), "got: {s}");
        assert!(!s.contains("hidden"), "got: {s}");
        assert_eq!(
            AnsiOscType::ProgramStatus(ProgramStatusCommand::Query, OscTerminator::St).to_string(),
            "ProgramStatus(Query)"
        );
    }

    #[test]
    fn osc_target_from_token_kitty_file_transfer_and_clipboard() {
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(5113)),
            OscTarget::KittyFileTransfer
        );
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(5522)),
            OscTarget::KittyClipboard
        );
        for neighbour in [5112, 5114, 5521, 5523] {
            assert_eq!(
                OscTarget::from(&AnsiOscToken::OscValue(neighbour)),
                OscTarget::Unknown
            );
        }
    }

    #[test]
    fn file_transfer_variants_display_and_debug_carry_no_payload() {
        use crate::buffer_states::file_transfer::{FtAction, FtData, FtName, FtSecret, SafeString};
        let mut command = FtCommand::new(FtAction::Send);
        command.id = SafeString::new("idmark");
        command.bypass = FtSecret::new("PASSWORDMARK".to_owned());
        command.name = FtName::Valid("PATHMARK".to_owned());
        command.data = FtData::Bytes(b"DATAMARK".to_vec());
        let file = AnsiOscType::KittyFileTransfer(Box::new(command));
        assert_eq!(file.to_string(), "KittyFileTransfer(Send)");
        for shown in [format!("{file:?}"), format!("{file:#?}"), file.to_string()] {
            for secret in ["PASSWORDMARK", "PATHMARK", "DATAMARK", "idmark"] {
                assert!(!shown.contains(secret), "{shown}");
            }
        }
        for (variant, text) in [
            (
                AnsiOscType::KittyFileTransferMalformed,
                "KittyFileTransferMalformed",
            ),
            (
                AnsiOscType::KittyFileTransferCancelled,
                "KittyFileTransferCancelled",
            ),
            (
                AnsiOscType::KittyClipboardCancelled,
                "KittyClipboardCancelled",
            ),
        ] {
            assert_eq!(variant.to_string(), text);
            assert_eq!(format!("{variant:?}"), text);
        }
    }

    #[test]
    fn parsed_kitty_clipboard_packet_shows_lengths_and_never_its_bytes() {
        use crate::buffer_states::kitty_clipboard::{
            ClipboardBytes, ClipboardLocation, KittyClipboardPacket, MetadataItems, PacketType,
            RequestTag,
        };
        let packet =
            AnsiOscType::KittyClipboard(KittyClipboardParse::Packet(KittyClipboardPacket {
                kind: PacketType::Write,
                location: ClipboardLocation::Clipboard,
                mime: None,
                name: None,
                pw: Some(ClipboardBytes::new(b"SECRETPW".to_vec())),
                id: RequestTag::sanitise(b"SECRETID"),
                payload: ClipboardBytes::new(b"SECRETDATA".to_vec()),
                metadata: MetadataItems::AllPairs,
            }));
        for shown in [
            packet.to_string(),
            format!("{packet:?}"),
            format!("{packet:#?}"),
        ] {
            assert!(!shown.contains("SECRET"), "got: {shown}");
            assert!(shown.contains("10 bytes"), "got: {shown}");
        }
    }

    #[test]
    fn oversize_variants_display_and_debug_carry_no_body() {
        assert_eq!(
            AnsiOscType::KittyFileTransferOversize.to_string(),
            "KittyFileTransferOversize"
        );
        assert_eq!(
            AnsiOscType::KittyClipboardOversize.to_string(),
            "KittyClipboardOversize"
        );
        assert_eq!(
            format!("{:?}", AnsiOscType::KittyClipboardOversize),
            "KittyClipboardOversize"
        );
    }

    #[test]
    fn cancelled_variants_display_and_debug_carry_no_body() {
        assert_eq!(
            AnsiOscType::KittyFileTransferCancelled.to_string(),
            "KittyFileTransferCancelled"
        );
        assert_eq!(
            AnsiOscType::KittyClipboardCancelled.to_string(),
            "KittyClipboardCancelled"
        );
        assert_eq!(
            format!("{:?}", AnsiOscType::KittyClipboardCancelled),
            "KittyClipboardCancelled"
        );
    }

    #[test]
    fn display_ansi_osc_prompt_start_seen() {
        assert_eq!(AnsiOscType::PromptStartSeen.to_string(), "PromptStartSeen");
    }

    #[test]
    fn display_and_debug_ansi_osc_text_sizing_omit_the_text() {
        let text = TextSizingText::from_bytes(b"SECRETPAYLOAD").unwrap();
        let osc = AnsiOscType::TextSizing(TextSizing::default(), text);
        for shown in [osc.to_string(), format!("{osc:?}")] {
            assert!(!shown.contains("SECRET"), "got: {shown}");
            assert!(shown.contains("13"), "got: {shown}");
        }
    }

    #[test]
    fn osc_target_from_token_colour_control_and_stack() {
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(21)),
            OscTarget::ColorControl
        );
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(30001)),
            OscTarget::PushColors
        );
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(30101)),
            OscTarget::PopColors
        );
        for neighbour in [20, 23, 30000, 30002, 30100, 30102] {
            assert_eq!(
                OscTarget::from(&AnsiOscToken::OscValue(neighbour)),
                OscTarget::Unknown
            );
        }
        assert_eq!(
            "30001".parse::<AnsiOscToken>(),
            Ok(AnsiOscToken::OscValue(30001))
        );
    }

    #[test]
    fn display_ansi_osc_colour_control_shows_counts_not_keys() {
        use crate::buffer_states::osc_color_control::{
            ColorControlItem, ColorControlKey, ColorControlOp, PaletteKey,
        };
        let osc = AnsiOscType::ColorControl(
            vec![
                ColorControlItem::Known {
                    key: ColorControlKey::Palette(PaletteKey::plain(1)),
                    op: ColorControlOp::Query,
                },
                ColorControlItem::Unknown(Box::from(&b"SECRETKEY"[..])),
            ],
            OscTerminator::St,
        );
        assert_eq!(osc.to_string(), "ColorControl(2 items)");
        assert_eq!(AnsiOscType::PushColors.to_string(), "PushColors");
        assert_eq!(AnsiOscType::PopColors.to_string(), "PopColors");
    }

    #[test]
    fn osc_target_from_token_unknown() {
        assert_eq!(
            OscTarget::from(&AnsiOscToken::OscValue(999)),
            OscTarget::Unknown
        );
        assert_eq!(
            OscTarget::from(&AnsiOscToken::String("something".to_string())),
            OscTarget::Unknown
        );
    }
}
