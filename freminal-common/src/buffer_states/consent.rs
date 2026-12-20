// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Protocol consent request types.
//!
//! What a program in a pane asks permission for, how the request is bounded,
//! and how the user answered.

use std::fmt;
use std::ops::RangeInclusive;

/// Most requested paths a file-transfer consent request carries; the rest are
/// counted in [`RequestedPaths::overflow`], not carried.
pub const MAX_CONSENT_PATHS: usize = 16;

/// Most bytes of one requested path a consent request carries.
pub const MAX_CONSENT_PATH_BYTES: usize = 256;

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
        let files = ConsentProtocol::file_receive([marker, "/tmp/other"]);
        for protocol in [&clipboard, &files] {
            let text = format!("{protocol:?}");
            assert!(!text.contains("MARKER"), "{text}");
            assert!(!text.contains("xyz"), "{text}");
        }
        let paths = RequestedPaths::new([marker]);
        assert!(!format!("{paths:?}").contains("MARKER"));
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
