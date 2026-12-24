// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Protocol consent request types.
//!
//! What a program in a pane asks permission for, how the request is bounded,
//! and how the user answered.

use std::fmt::{self, Write};
use std::ops::RangeInclusive;

use super::file_transfer::MAX_FT_PATH_BYTES;

/// Most requested paths a file-transfer consent request carries; the rest are
/// counted in [`RequestedPaths::overflow`], not carried.
///
/// A receive session may announce at most this many paths, so in practice
/// every one is carried and the prompt shows the whole request.
pub const MAX_CONSENT_PATHS: usize = 1024;

/// Most bytes of the program-supplied name a clipboard consent request carries.
pub const MAX_CONSENT_NAME_BYTES: usize = 128;

/// Format controls removed from claimed text.
///
/// They draw nothing themselves but reorder or hide the text around them, so a
/// program could use them to make a claim read as something else:
/// bidirectional controls, zero-width characters, word joiners and the
/// byte-order mark.
const FORMAT_CONTROLS: &[RangeInclusive<char>] = &[
    '\u{061C}'..='\u{061C}',
    '\u{200B}'..='\u{200F}',
    '\u{202A}'..='\u{202E}',
    '\u{2060}'..='\u{2064}',
    '\u{2066}'..='\u{2069}',
    '\u{FEFF}'..='\u{FEFF}',
];

/// Whether `c` is removed from claimed text: a control or format character.
fn is_unshown(c: char) -> bool {
    c.is_control() || FORMAT_CONTROLS.iter().any(|range| range.contains(&c))
}

/// Every code point of general category `Cf` (format), `Zl` (line separator)
/// or `Zp` (paragraph separator) in the vendored Unicode data.
///
/// `Cc` is `char::is_control`. A test checks this table against
/// `DerivedGeneralCategory.txt`, so it cannot drift from the data the width
/// tables are generated from.
const INVISIBLE_FORMAT_AND_SEPARATORS: &[RangeInclusive<char>] = &[
    '\u{00AD}'..='\u{00AD}',
    '\u{0600}'..='\u{0605}',
    '\u{061C}'..='\u{061C}',
    '\u{06DD}'..='\u{06DD}',
    '\u{070F}'..='\u{070F}',
    '\u{0890}'..='\u{0891}',
    '\u{08E2}'..='\u{08E2}',
    '\u{180E}'..='\u{180E}',
    '\u{200B}'..='\u{200F}',
    '\u{2028}'..='\u{2029}',
    '\u{202A}'..='\u{202E}',
    '\u{2060}'..='\u{2064}',
    '\u{2066}'..='\u{206F}',
    '\u{FEFF}'..='\u{FEFF}',
    '\u{FFF9}'..='\u{FFFB}',
    '\u{110BD}'..='\u{110BD}',
    '\u{110CD}'..='\u{110CD}',
    '\u{13430}'..='\u{1343F}',
    '\u{1BCA0}'..='\u{1BCA3}',
    '\u{1D173}'..='\u{1D17A}',
    '\u{E0001}'..='\u{E0001}',
    '\u{E0020}'..='\u{E007F}',
];

/// Whether a path shows `c` as an escape: a control (`Cc`), format (`Cf`) or
/// line or paragraph separator (`Zl`, `Zp`) character.
fn is_escaped_in_path(c: char) -> bool {
    c.is_control()
        || INVISIBLE_FORMAT_AND_SEPARATORS
            .iter()
            .any(|range| range.contains(&c))
}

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

/// Text a program supplied, shown to the user as the program's claim: control and
/// format characters are removed and the length is capped when it is built, so
/// nothing later has to remember to.
///
/// `Debug` prints only the length: the text is whatever the program chose, and
/// a log line must not carry it.
#[derive(Clone, PartialEq, Eq)]
pub struct ClaimedText(String);

impl fmt::Debug for ClaimedText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ClaimedText(<{} bytes>)", self.0.len())
    }
}

impl ClaimedText {
    /// A program-supplied name: sanitised and capped at
    /// [`MAX_CONSENT_NAME_BYTES`].
    #[must_use]
    pub fn name(raw: &str) -> Self {
        Self::capped(raw, MAX_CONSENT_NAME_BYTES)
    }

    fn capped(raw: &str, max_bytes: usize) -> Self {
        let mut text = String::new();
        for c in raw.chars().filter(|c| !is_unshown(*c)) {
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

/// Whether a [`ShownPath`] holds the whole path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathFit {
    /// The escaped path fits in [`MAX_FT_PATH_BYTES`] and is shown whole.
    Whole,
    /// It does not fit: the text is its escaped form cut at a character
    /// boundary and followed by an ellipsis.
    Cut,
}

/// A path shown to the user with every control and format character written
/// out as a visible escape (`\u{202E}`).
///
/// A path must not read as a different one that exists. Removing such
/// characters (as [`ClaimedText`] does for names) would make `a<RLO>b` display
/// as `ab`, a path that may be a real, different file.
///
/// A literal backslash is escaped as `\\`, so a file name that contains the
/// text `\u{202E}` shows as `\\u{202E}` and can never read the same as a real
/// U+202E, which shows as `\u{202E}`.
///
/// The escaped text is at most [`MAX_FT_PATH_BYTES`] bytes, so a request of
/// many paths holds a bounded amount. A path whose escaped form is longer is
/// [`PathFit::Cut`]: the text is the escaped form up to the cap (never inside
/// a character or an escape) followed by `…`, and the caller must not treat
/// the path as shown in full.
///
/// `Debug` prints only the length and the fit: the path is whatever the program
/// chose, and a log line must not carry it.
#[derive(Clone, PartialEq, Eq)]
pub struct ShownPath {
    text: String,
    fit: PathFit,
}

impl fmt::Debug for ShownPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ShownPath(<{} bytes>, {:?})", self.text.len(), self.fit)
    }
}

impl ShownPath {
    /// `raw` with every unshown character escaped as `\u{XXXX}` (uppercase
    /// hexadecimal, at least four digits) and every backslash as `\\`.
    #[must_use]
    pub fn new(raw: &str) -> Self {
        let mut text = String::new();
        let mut piece = String::new();
        for c in raw.chars() {
            piece.clear();
            if c == '\\' {
                piece.push_str("\\\\");
            } else if is_escaped_in_path(c) {
                // Writing to a `String` cannot fail.
                let _ = write!(piece, "\\u{{{:04X}}}", u32::from(c));
            } else {
                piece.push(c);
            }
            if text.len().saturating_add(piece.len()) > MAX_FT_PATH_BYTES {
                text.push('…');
                return Self {
                    text,
                    fit: PathFit::Cut,
                };
            }
            text.push_str(&piece);
        }
        Self {
            text,
            fit: PathFit::Whole,
        }
    }

    /// The text, with escapes in place of unshown characters.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Whether the text is the whole path.
    #[must_use]
    pub const fn fit(&self) -> PathFit {
        self.fit
    }
}

/// What a requested path is, as the terminal found it when it was asked about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestedKind {
    /// A directory: it and everything inside it is read.
    Directory,
    /// A regular file.
    File,
    /// A symbolic link: it is sent as a link and not followed.
    Symlink,
    /// Something that is not a regular file, directory or link (a FIFO, a
    /// socket, a device). It is skipped.
    Other,
    /// Not found, not allowed or not a usable name. It is skipped.
    Skipped,
    /// Its escaped form is too long to show in full ([`PathFit::Cut`]). It is
    /// skipped: nothing is read that the user was not shown.
    TooLongToShow,
}

/// One path a receive request names: what will be read, and what it is.
///
/// A path whose directory part passes through a symbolic link also carries the
/// path that is really read, so the user is not shown only the lexical one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestedPath {
    path: ShownPath,
    kind: RequestedKind,
    /// Where the path really is, when a directory above it is a symbolic link.
    through_link: Option<ShownPath>,
}

impl RequestedPath {
    /// `raw` (escaped for display) as a thing of `kind`; a path too long to
    /// show in full is [`RequestedKind::TooLongToShow`] whatever `kind` says.
    #[must_use]
    pub fn new(raw: &str, kind: RequestedKind) -> Self {
        let path = ShownPath::new(raw);
        let kind = match path.fit() {
            PathFit::Whole => kind,
            PathFit::Cut => RequestedKind::TooLongToShow,
        };
        Self {
            path,
            kind,
            through_link: None,
        }
    }

    /// This path, reached through a symbolic link to `canonical` (its full
    /// resolved path). `canonical` is escaped and capped like the path; if it
    /// does not fit, the path is [`RequestedKind::TooLongToShow`].
    #[must_use]
    pub fn reached_through_link(mut self, canonical: &str) -> Self {
        let shown = ShownPath::new(canonical);
        if shown.fit() == PathFit::Cut {
            self.kind = RequestedKind::TooLongToShow;
        }
        self.through_link = Some(shown);
        self
    }

    /// The resolved path when the requested one is reached through a symbolic
    /// link, `None` for a path that is not.
    #[must_use]
    pub const fn through_link(&self) -> Option<&ShownPath> {
        self.through_link.as_ref()
    }

    /// The path as shown.
    #[must_use]
    pub const fn path(&self) -> &ShownPath {
        &self.path
    }

    /// What the path is.
    #[must_use]
    pub const fn kind(&self) -> RequestedKind {
        self.kind
    }
}

/// The paths a receive-direction file-transfer request names, capped in count.
/// Each is carried in full, with what it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestedPaths {
    paths: Vec<RequestedPath>,
    overflow: usize,
}

impl RequestedPaths {
    /// The first [`MAX_CONSENT_PATHS`] of `paths`; the rest are counted, not
    /// carried.
    #[must_use]
    pub fn new<I, S>(paths: I) -> Self
    where
        I: IntoIterator<Item = (S, RequestedKind)>,
        S: AsRef<str>,
    {
        Self::from_requested(
            paths
                .into_iter()
                .map(|(path, kind)| RequestedPath::new(path.as_ref(), kind)),
        )
    }

    /// The first [`MAX_CONSENT_PATHS`] of `paths`; the rest are counted, not
    /// carried.
    #[must_use]
    pub fn from_requested<I>(paths: I) -> Self
    where
        I: IntoIterator<Item = RequestedPath>,
    {
        let mut kept = Vec::new();
        let mut overflow = 0_usize;
        for path in paths {
            if kept.len() < MAX_CONSENT_PATHS {
                kept.push(path);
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
    pub fn paths(&self) -> &[RequestedPath] {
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

/// Which kitty graphics medium an image-file request reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFileMedium {
    /// A regular file (`t=f`).
    File,
    /// A temporary file, deleted after it is read (`t=t`).
    TempFile,
    /// A POSIX shared-memory object, removed after it is read (`t=s`).
    SharedMemory,
}

impl ImageFileMedium {
    /// Whether reading the image also removes the file or object.
    #[must_use]
    pub const fn deletes_after_reading(self) -> bool {
        match self {
            Self::File => false,
            Self::TempFile | Self::SharedMemory => true,
        }
    }
}

/// What a protocol consent request asks permission for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConsentProtocol {
    /// A program asks the terminal to read an image from a file or a
    /// shared-memory object.
    ImageFile {
        /// Which medium is read.
        medium: ImageFileMedium,
        /// The path or object name the program gave, shown as its claim.
        shown: ShownPath,
    },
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

    /// A receive-direction file-transfer request for `paths`, each with what
    /// it is.
    #[must_use]
    pub fn file_receive_kinds<I, S>(paths: I) -> Self
    where
        I: IntoIterator<Item = (S, RequestedKind)>,
        S: AsRef<str>,
    {
        Self::FileTransfer {
            direction: TransferDirection::Receive(RequestedPaths::new(paths)),
        }
    }

    /// A receive-direction file-transfer request for `paths` as built.
    #[must_use]
    pub fn file_receive_requested<I>(paths: I) -> Self
    where
        I: IntoIterator<Item = RequestedPath>,
    {
        Self::FileTransfer {
            direction: TransferDirection::Receive(RequestedPaths::from_requested(paths)),
        }
    }

    /// A receive-direction file-transfer request for `paths`, every one a
    /// regular file.
    #[must_use]
    pub fn file_receive<I, S>(paths: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self::file_receive_kinds(paths.into_iter().map(|path| (path, RequestedKind::File)))
    }

    /// An image-file request for `path_or_name` read through `medium`; the
    /// text is escaped and capped as a requested path is.
    #[must_use]
    pub fn image_file(medium: ImageFileMedium, path_or_name: &str) -> Self {
        Self::ImageFile {
            medium,
            shown: ShownPath::new(path_or_name),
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

    /// Heap bytes the request holds while queued: its path and name text,
    /// including the resolved path of each path reached through a symbolic
    /// link, and an image-file request's shown path or object name.
    ///
    /// A receive request holds at most
    /// [`MAX_CONSENT_PATHS`] × 2 × ([`MAX_FT_PATH_BYTES`] + 3) bytes: up to
    /// 1,024 paths, each with a resolved form, each text at most
    /// [`MAX_FT_PATH_BYTES`] bytes plus the three-byte ellipsis.
    #[must_use]
    pub fn payload_bytes(&self) -> usize {
        match self {
            Self::ImageFile { shown, .. } => shown.as_str().len(),
            Self::FileTransfer {
                direction: TransferDirection::Send,
            } => 0,
            Self::FileTransfer {
                direction: TransferDirection::Receive(paths),
            } => paths.paths().iter().fold(0_usize, |sum, requested| {
                let through = requested
                    .through_link()
                    .map_or(0, |shown| shown.as_str().len());
                sum.saturating_add(requested.path().as_str().len())
                    .saturating_add(through)
            }),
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

/// Why a consent request was refused without the user being asked.
///
/// Distinct from [`ConsentDecision::Denied`], which is the user's own answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsentNotAsked {
    /// The PTY thread's budget of outstanding reports was full, so the request
    /// was dropped before the GUI saw it.
    ReportBudgetFull,
    /// The GUI's prompt queue for the pane was full, so no prompt was shown.
    PromptQueueFull,
}

/// How a consent request was settled: the user decided, or nobody was asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsentAnswer {
    /// The user answered the prompt.
    Decided(ConsentDecision),
    /// No prompt was shown, for this reason.
    NotAsked(ConsentNotAsked),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claimed_text_debug_prints_only_the_length() {
        let text = ClaimedText::name("SECRET-MARKER-xyz");
        assert_eq!(format!("{text:?}"), "ClaimedText(<17 bytes>)");
    }

    #[test]
    fn a_marker_never_reaches_the_debug_output_of_a_consent_request() {
        let marker = "SECRET-MARKER-xyz";
        let clipboard = ConsentProtocol::clipboard(
            ClipboardOperation::Read,
            ClipboardLocation::Clipboard,
            Some(marker),
        );
        let text = format!("{clipboard:?}");
        assert!(!text.contains("MARKER"), "{text}");
        assert!(!text.contains("xyz"), "{text}");
    }

    #[test]
    fn a_marker_path_never_reaches_the_debug_output_of_a_file_receive() {
        let marker = "/SECRET-MARKER-xyz/file";
        let receive = ConsentProtocol::file_receive([marker]);
        let linked = ConsentProtocol::file_receive_requested([RequestedPath::new(
            marker,
            RequestedKind::File,
        )
        .reached_through_link("/LINK-MARKER-xyz")]);
        let paths = RequestedPaths::new([(marker, RequestedKind::File)]);
        for text in [
            format!("{receive:?}"),
            format!("{linked:?}"),
            format!("{paths:?}"),
            format!("{:?}", ShownPath::new(marker)),
        ] {
            assert!(!text.contains("MARKER"), "{text}");
            assert!(!text.contains("xyz"), "{text}");
        }
        assert_eq!(
            format!("{:?}", ShownPath::new("abc")),
            "ShownPath(<3 bytes>, Whole)"
        );
    }

    #[test]
    fn a_path_exactly_at_the_cap_is_kept_whole() {
        let raw = "p".repeat(MAX_FT_PATH_BYTES);
        assert_eq!(ShownPath::new(&raw).as_str(), raw);
    }

    #[test]
    fn a_path_one_byte_over_the_cap_is_cut_and_marked() {
        let raw = "p".repeat(MAX_FT_PATH_BYTES + 1);
        let shown = ShownPath::new(&raw);
        assert_eq!(shown.fit(), PathFit::Cut);
        assert_eq!(
            shown.as_str(),
            format!("{}…", "p".repeat(MAX_FT_PATH_BYTES))
        );
        assert_eq!(
            ShownPath::new(&"p".repeat(MAX_FT_PATH_BYTES)).fit(),
            PathFit::Whole
        );
    }

    #[test]
    fn a_backslash_is_escaped_so_literal_text_never_reads_as_an_escape() {
        let literal = ShownPath::new("/a\\u{202E}b");
        let real = ShownPath::new("/a\u{202E}b");
        assert_eq!(literal.as_str(), "/a\\\\u{202E}b");
        assert_eq!(real.as_str(), "/a\\u{202E}b");
        assert_ne!(literal, real);
        assert_eq!(ShownPath::new("a\\b").as_str(), "a\\\\b");
    }

    #[test]
    fn a_path_of_control_characters_too_long_to_show_is_too_long_to_show() {
        let raw = "\x1b".repeat(4000);
        let requested = RequestedPath::new(&raw, RequestedKind::File);
        assert_eq!(requested.kind(), RequestedKind::TooLongToShow);
        assert_eq!(requested.path().fit(), PathFit::Cut);
        let text = requested.path().as_str();
        assert!(text.len() <= MAX_FT_PATH_BYTES + '…'.len_utf8());
        assert!(text.ends_with('…'));
        // Whole escapes only: the cut never leaves half of one.
        assert!(text.trim_end_matches('…').ends_with("\\u{001B}"));
    }

    #[test]
    fn a_request_of_too_long_paths_holds_a_bounded_amount() {
        let raw = "\x1b".repeat(4000);
        let request = ConsentProtocol::file_receive_kinds(
            (0..MAX_CONSENT_PATHS).map(|_| (&raw, RequestedKind::File)),
        );
        assert!(
            request.payload_bytes() <= MAX_CONSENT_PATHS * (MAX_FT_PATH_BYTES + '…'.len_utf8())
        );
    }

    #[test]
    fn a_path_reached_through_a_link_carries_its_resolved_form_and_counts_it() {
        let plain = RequestedPath::new("/a/b", RequestedKind::File);
        let linked =
            RequestedPath::new("/a/b", RequestedKind::File).reached_through_link("/real\u{202E}/b");

        assert_eq!(plain.through_link(), None);
        assert_eq!(linked.kind(), RequestedKind::File);
        assert_eq!(
            linked.through_link().map(ShownPath::as_str),
            Some("/real\\u{202E}/b")
        );
        let request = ConsentProtocol::file_receive_requested([linked]);
        assert_eq!(
            request.payload_bytes(),
            "/a/b".len() + "/real\\u{202E}/b".len()
        );
    }

    #[test]
    fn a_resolved_form_too_long_to_show_makes_the_path_too_long_to_show() {
        let long = "/".to_owned() + &"a".repeat(MAX_FT_PATH_BYTES);
        let requested = RequestedPath::new("/a/b", RequestedKind::File).reached_through_link(&long);

        assert_eq!(requested.kind(), RequestedKind::TooLongToShow);
        assert_eq!(
            requested.through_link().map(ShownPath::fit),
            Some(PathFit::Cut)
        );
    }

    #[test]
    fn a_request_of_linked_too_long_paths_holds_the_documented_bound() {
        let raw = "\x1b".repeat(4000);
        let request = ConsentProtocol::file_receive_requested(
            (0..MAX_CONSENT_PATHS)
                .map(|_| RequestedPath::new(&raw, RequestedKind::File).reached_through_link(&raw)),
        );
        assert!(
            request.payload_bytes() <= MAX_CONSENT_PATHS * 2 * (MAX_FT_PATH_BYTES + '…'.len_utf8())
        );
    }

    #[test]
    fn a_path_shows_a_bidi_override_as_an_escape_not_as_nothing() {
        assert_eq!(
            ShownPath::new("/tmp/a\u{202E}b").as_str(),
            "/tmp/a\\u{202E}b"
        );
    }

    #[test]
    fn a_path_shows_a_zero_width_space_and_a_byte_order_mark_as_escapes() {
        assert_eq!(
            ShownPath::new("/a\u{200B}b\u{FEFF}c").as_str(),
            "/a\\u{200B}b\\u{FEFF}c"
        );
    }

    #[test]
    fn a_path_shows_c0_and_c1_controls_as_escapes_of_at_least_four_digits() {
        assert_eq!(
            ShownPath::new("/a\x1bb\u{9b}c\nd").as_str(),
            "/a\\u{001B}b\\u{009B}c\\u{000A}d"
        );
    }

    #[test]
    fn a_path_escape_is_uppercase_hex() {
        assert_eq!(ShownPath::new("\u{200f}").as_str(), "\\u{200F}");
    }

    #[test]
    fn a_path_keeps_ordinary_text_including_non_ascii() {
        assert_eq!(ShownPath::new("/home/é/日本").as_str(), "/home/é/日本");
    }

    #[test]
    fn a_name_still_removes_what_a_path_escapes() {
        let raw = "a\u{202E}b\u{200B}c\x1bd\u{9b}e\u{FEFF}f";
        assert_eq!(ClaimedText::name(raw).as_str(), "abcdef");
    }

    #[test]
    fn a_path_escapes_format_and_separator_characters_a_name_keeps() {
        for c in [
            '\u{00AD}',
            '\u{180E}',
            '\u{2028}',
            '\u{2029}',
            '\u{206A}',
            '\u{FFF9}',
            '\u{E0041}',
        ] {
            let shown = ShownPath::new(&format!("a{c}b"));
            assert_eq!(
                shown.as_str(),
                format!("a\\u{{{:04X}}}b", u32::from(c)),
                "{c:?}"
            );
        }
        assert_eq!(ClaimedText::name("a\u{00AD}b").as_str(), "a\u{00AD}b");
    }

    #[test]
    fn the_escaped_format_table_matches_the_vendored_general_categories() {
        let data = include_str!("../../data/unicode-17/DerivedGeneralCategory.txt");
        let mut from_data = Vec::new();
        for line in data.lines() {
            let Some((range, rest)) = line.split_once(';') else {
                continue;
            };
            let category = rest.split('#').next().unwrap_or("").trim();
            if !matches!(category, "Cf" | "Zl" | "Zp") {
                continue;
            }
            let range = range.trim();
            let (first, last) = range.split_once("..").unwrap_or((range, range));
            let first = u32::from_str_radix(first, 16).unwrap();
            let last = u32::from_str_radix(last, 16).unwrap();
            from_data.extend(first..=last);
        }
        from_data.sort_unstable();
        let mut from_table: Vec<u32> = INVISIBLE_FORMAT_AND_SEPARATORS
            .iter()
            .flat_map(|range| u32::from(*range.start())..=u32::from(*range.end()))
            .collect();
        from_table.sort_unstable();
        assert!(from_data.len() > 100, "the data was read");
        assert_eq!(from_table, from_data);
    }

    #[test]
    fn a_path_cut_never_splits_a_character() {
        let raw = "é".repeat(MAX_FT_PATH_BYTES);
        let shown = ShownPath::new(&raw);
        assert_eq!(shown.fit(), PathFit::Cut);
        let text = shown.as_str().trim_end_matches('…');
        assert!(text.len() <= MAX_FT_PATH_BYTES);
        assert!(text.chars().all(|c| c == 'é'));
    }

    #[test]
    fn a_full_request_of_maximum_length_paths_is_carried_in_full() {
        let long = "/".to_owned() + &"a".repeat(MAX_FT_PATH_BYTES - 1);
        let requested =
            RequestedPaths::new((0..MAX_CONSENT_PATHS).map(|_| (&long, RequestedKind::File)));
        assert_eq!(requested.paths().len(), MAX_CONSENT_PATHS);
        assert_eq!(requested.overflow(), 0);
        assert!(
            requested
                .paths()
                .iter()
                .all(|p| p.path().as_str() == long && p.kind() == RequestedKind::File)
        );
        let request = ConsentProtocol::file_receive_kinds(
            (0..MAX_CONSENT_PATHS).map(|_| (&long, RequestedKind::File)),
        );
        assert_eq!(
            request.payload_bytes(),
            MAX_CONSENT_PATHS * MAX_FT_PATH_BYTES
        );
    }

    #[test]
    fn payload_bytes_counts_the_escaped_text() {
        let request = ConsentProtocol::file_receive_kinds([("\u{202E}", RequestedKind::Skipped)]);
        assert_eq!(request.payload_bytes(), "\\u{202E}".len());
    }

    #[test]
    fn each_path_keeps_the_kind_it_was_given() {
        let requested = RequestedPaths::new([
            ("/d", RequestedKind::Directory),
            ("/l", RequestedKind::Symlink),
            ("/o", RequestedKind::Other),
            ("/s", RequestedKind::Skipped),
        ]);
        let kinds: Vec<RequestedKind> = requested.paths().iter().map(RequestedPath::kind).collect();
        assert_eq!(
            kinds,
            [
                RequestedKind::Directory,
                RequestedKind::Symlink,
                RequestedKind::Other,
                RequestedKind::Skipped
            ]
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
    fn bidirectional_and_zero_width_characters_are_removed() {
        let raw = "a\u{061C}b\u{200B}c\u{200F}d\u{202A}e\u{202E}f\u{2060}g\u{2064}h\u{2066}i\u{2069}j\u{FEFF}k";
        assert_eq!(ClaimedText::name(raw).as_str(), "abcdefghijk");
    }

    #[test]
    fn characters_next_to_the_removed_ranges_are_kept() {
        // One below and one above each range's ends.
        let raw = "\u{061B}\u{061D}\u{200A}\u{2010}\u{2029}\u{202F}\u{205F}\u{2065}\u{2065}\u{206A}\u{FEFE}\u{FF00}";
        assert_eq!(ClaimedText::name(raw).as_str(), raw);
    }

    #[test]
    fn paths_exactly_at_the_count_cap_have_no_overflow() {
        let paths: Vec<(String, RequestedKind)> = (0..MAX_CONSENT_PATHS)
            .map(|n| (format!("/f{n}"), RequestedKind::File))
            .collect();
        let requested = RequestedPaths::new(paths);
        assert_eq!(requested.paths().len(), MAX_CONSENT_PATHS);
        assert_eq!(requested.overflow(), 0);
    }

    #[test]
    fn paths_over_the_count_cap_are_counted_not_carried() {
        let paths: Vec<(String, RequestedKind)> = (0..MAX_CONSENT_PATHS + 3)
            .map(|n| (format!("/f{n}"), RequestedKind::File))
            .collect();
        let requested = RequestedPaths::new(paths);
        assert_eq!(requested.paths().len(), MAX_CONSENT_PATHS);
        assert_eq!(requested.overflow(), 3);
        assert_eq!(requested.paths()[0].path().as_str(), "/f0");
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
    fn a_marker_path_never_reaches_the_debug_output_of_an_image_file_request() {
        for medium in [
            ImageFileMedium::File,
            ImageFileMedium::TempFile,
            ImageFileMedium::SharedMemory,
        ] {
            let request = ConsentProtocol::image_file(medium, "/SECRET-MARKER-xyz/img.png");
            let text = format!("{request:?}");
            assert!(!text.contains("MARKER"), "{text}");
            assert!(!text.contains("xyz"), "{text}");
        }
    }

    #[test]
    fn an_image_file_path_is_capped_and_escaped_like_a_receive_path() {
        let long = "p".repeat(MAX_FT_PATH_BYTES + 10);
        let ConsentProtocol::ImageFile { shown, .. } =
            ConsentProtocol::image_file(ImageFileMedium::File, &long)
        else {
            unreachable!("image_file builds an ImageFile");
        };
        assert_eq!(shown.fit(), PathFit::Cut);
        assert_eq!(
            shown.as_str(),
            format!("{}…", "p".repeat(MAX_FT_PATH_BYTES))
        );

        let ConsentProtocol::ImageFile { shown, .. } =
            ConsentProtocol::image_file(ImageFileMedium::File, "/a\u{202E}b\u{7}c")
        else {
            unreachable!("image_file builds an ImageFile");
        };
        assert_eq!(shown.as_str(), "/a\\u{202E}b\\u{0007}c");
    }

    #[test]
    fn an_image_file_request_counts_its_shown_text() {
        let request = ConsentProtocol::image_file(ImageFileMedium::File, "/ab/c.png");
        assert_eq!(request.payload_bytes(), 9);
        let escaped = ConsentProtocol::image_file(ImageFileMedium::TempFile, "\u{202E}");
        assert_eq!(escaped.payload_bytes(), "\\u{202E}".len());
    }

    #[test]
    fn only_temp_files_and_shared_memory_delete_after_reading() {
        assert!(!ImageFileMedium::File.deletes_after_reading());
        assert!(ImageFileMedium::TempFile.deletes_after_reading());
        assert!(ImageFileMedium::SharedMemory.deletes_after_reading());
    }

    #[test]
    fn a_consent_id_round_trips() {
        assert_eq!(ConsentId::new(7).get(), 7);
    }
}
